# RippleDiff — Software Design Document

**Version:** 1.1 (V1 design baseline; naming and public-repository update)  
**Date:** 2026-11-29  
**Status:** Proposed architecture; approved product direction, engine choices pending research gates  
**Audience:** maintainers, contributors, reviewers  
**Proposed product name:** RippleDiff (maintainer approval and registry checks pending)  
**Distribution:** open source; public GitHub repository from day one; Apache-2.0 (approved by maintainer)  
**First analyzed language:** Python; core implementation: Rust

## 1. Executive summary

RippleDiff is a local-first, open-source interactive behavioral diff for pull requests. Its purpose is to reduce the manual review burden created by high-volume code changes, including AI-generated changes, without asking another AI to decide whether a PR is correct.

The reviewer selects a changed Python callable (function or method), sees direct and transitive callers, follows its values into assignments, parameters, conditions, return values and known effect boundaries, and compares the base and head versions. An interactive scenario panel allows the reviewer to change inputs and manually supply missing external results, then inspect intermediate and final values in both versions. Static analysis does not import or execute the analyzed repository. Simulation is explicitly opt-in and evaluates only a supported, bounded, isolated slice; it does not deploy the service, connect to integrations or install the target project's dependencies.

The product ships as a Rust CLI producing a portable interactive HTML report, canonical JSON and a concise Markdown/Mermaid PR summary. Python is the first language adapter, not a restriction on the common graph model. No mandatory cloud, server, database, LLM or telemetry. The central differentiator is the combination of impact discovery and paired, user-controlled value simulation, including changes that do not alter the final observed output.

This document defines the complete V1 release target; research spikes and pre-1.0 releases deliver vertical slices of it. It does not assert that any proposed dependency or feature has already been implemented or benchmarked.

## 2. Problem, users and product principles

### 2.1 Problem

Line diffs obscure transitive effects. A one-line modification can affect a caller that is not in the PR, a downstream branch, API output or side-effect boundary. Unit tests may pass because they exercise limited scenarios or assert only a final value. Enterprise services may require databases, queues, model artifacts, credentials and other systems that cannot be reproduced for every review. A useful tool must operate on source snapshots and represent what is not known, rather than pretending to verify integration behavior.

### 2.2 Target users and workflows

| Persona | Job to be done | Typical workflow |
|---|---|---|
| Developer | Understand an unfamiliar change before submitting or merging | Local analysis of a feature branch; inspect one callable; adjust inputs |
| Reviewer / tech lead | Prioritize the changed logic and downstream effects | Read compact PR comment, open artifact, follow source evidence |
| QA / SDET | Discover missing edge cases and potential regressions | Explore scenario inputs and branch boundaries; export a reproducer |
| Open-source contributor | Extend analysis or report capabilities | Run deterministic fixtures; implement adapter/rule with tests |

### 2.3 Principles (normative)

- Reuse first; implement only verified gaps. Pin, test and audit third-party components before adoption.
- Evidence first: every reported relationship has a source location or a documented reason it is unknown.
- Local first and private by default: no mandatory transmission of source or reports; CI artifact upload is explicit and controlled by the repository owner.
- No AI dependence: results are generated algorithmically; the tool never treats generated prose as proof.
- Be useful when incomplete: separate syntax facts, possible dependencies, observed scenario results and unknowns.
- No false guarantee: same result in one scenario is not equivalence; no result is an automatic merge approval.
- Keep V1 small: one distributable CLI, a report, one language adapter; no service infrastructure.

## 3. Scope and exclusions

| ID | V1 requirement | Priority |
|---|---|---|
| F01 | Resolve two immutable Git commits, with PR merge-base mode and explicit direct mode | Must |
| F02 | Detect added, removed, modified callables and structural-only changes | Must |
| F03 | Index Python symbols, imports and callsites; distinguish same-name symbols | Must |
| F04 | Show direct and transitive callers for both snapshots, including removed relationships | Must |
| F05 | Trace supported data/control dependencies: assignments, arguments, return values, predicates | Must |
| F06 | Separate proven source relationships from possible and unresolved relationships | Must |
| F07 | Match before/after nodes; expose changes in code, graph topology and scenario values independently | Must |
| F08 | Select a bounded scenario entrypoint and supply common inputs and explicit stubs | Must |
| F09 | Evaluate supported logic in isolation, show intermediate and final values/branches and unknowns | Must |
| F10 | Interactive graph, inspector, inputs, before/after modes, scenario import/export | Must |
| F11 | Standalone offline HTML, JSON, Markdown and Mermaid exports | Must |
| F12 | Local CLI plus CI integration examples and artifact links | Must |
| F13 | PyPI wheel packaging and standalone releases for tested platform matrix | Must |
| F14 | Language-neutral graph/schema and adapter boundary | Must |
| F15 | Deterministic fixtures, license audit, contribution and security docs | Must |
| F16 | Incremental index/cache | Deferred unless measured bottleneck justifies it |
| F17 | Automatic counterexample generation, mutation testing, execution tracing | Out of V1 |

Out of scope: LLM reviewer, risk scoring, auto-merge, full Python interpreter, complete program equivalence, production execution/replay, dependency installation, multi-repository tracing, live integration calls, full heap/alias analysis, exhaustive dynamic dispatch, general symbolic execution, new language adapters, IDE plugin, hosted SaaS, account system, database, background service, graph database, plugin marketplace. Existing unit tests can provide an oracle for trusted fixtures during development; no pytest plugin is required for V1.

## 4. Reference scenario and expected outcome

The existing checkout fixture is the first vertical slice. `shop.pricing.calculate_discount` changes from `price * discount` to `price * min(discount, 0.2)`. `calculate_total` uses its return; `create_order` makes a shipping decision from the total; `checkout` returns the final amount with an external fee. `audit_discount` calls the changed function but ignores its return. A different module contains a same-name function that must not be linked.

```mermaid
graph TD
  D[calculate_discount: changed] --> T[calculate_total]
  D -. call only .-> A[audit_discount]
  T --> O[create_order]
  O --> C[checkout]
  F[external fee: manual stub] --> C
```

Impact direction shown here is producer to consumer, not the direction of CALLS edges in the serialized graph.

| Shared scenario | Base | Head |
|---|---:|---:|
| Price | 100 | 100 |
| Discount input | 0.30 | 0.30 |
| Discount amount | 30.0 | 20.0 |
| Order total before shipping (`total`) | 70.0 | 80.0 |
| Free shipping (`total > 75`) | False | True |
| Shipping | 10 | 0 |
| Stubbed fee | 2 | 2 |
| Final output | 82.0 | 82.0 |

Values are shown with their Python types: discount, total and final output are `float`; shipping and the stubbed fee are `int`.

The report must show the different intermediate values and selected branch even when the final value is equal. At 40% discount, final values are 72 and 82. At 10%, both are 92. At 25%, the old `total` is exactly 75.0 and does not receive free shipping; results are 87 and 82. These are fixture expectations, not results for the future analyzer. `fixtures/checkout/check_oracle.py` is a trusted reference implementation; never apply this execution strategy to arbitrary target repositories.

## 5. System context and high-level architecture

```mermaid
flowchart TD
  G[Local Git repository] --> S[Immutable snapshot reader]
  S --> B[Base Python adapter]
  S --> H[Head Python adapter]
  B --> N[Canonical graph model]
  H --> N
  N --> D[Change matching and impact traversal]
  D --> P[Bounded slice and scenario builder]
  P --> R[Isolated evaluator adapter]
  D --> O[Report model]
  R --> O
  O --> J[analysis.json]
  O --> W[Offline HTML]
  O --> M[Markdown and Mermaid]
```

### 5.1 Logical components

| Component | Owns | Does not own |
|---|---|---|
| Git reader | Commit selection, tracked files, diff and provenance | Checkout, hooks, dependency installation |
| Language adapter | Parsing, lexical scopes, symbol resolution, source facts, language-specific semantics | UI and PR publication |
| Canonical graph | Nodes, typed edges, evidence, traversal, diagnostics | Python-specific assumptions |
| Graph diff | Alignment, topology changes, code status, impact paths | Claiming semantic equivalence |
| Slice builder | Relevant dependencies, boundary discovery, supported subset validation | Arbitrary source execution |
| Scenario engine | Input mapping, validation, runtime lifecycle, traces, comparisons | Live integration access |
| Report renderer | JSON, offline HTML, Mermaid, Markdown | Recomputing static analysis |
| CLI | User workflow, configuration, exit statuses, diagnostics | Network service |

### 5.2 Implementation layout

One Cargo package at first; split crates only when a measured build, ownership or reuse need emerges.

```text
ripplediff/
  Cargo.toml                 # locked Rust dependencies
  pyproject.toml             # Maturin binary wheels
  src/
    main.rs                  # clap CLI
    git/                     # immutable Git snapshots
    model/                   # public graph/report types
    languages/
      mod.rs                 # adapter interface
      python/                # parser, resolver, semantics
    analysis/                # call graph, data/control graph, impact
    diff/                    # stable alignment, change classification
    simulation/              # slices, scenarios, runtime adapter
    report/                  # JSON, Markdown, HTML bundling
  frontend/                  # Vite, React, graph UI, worker
  fixtures/                  # trusted synthetic projects
  tests/                     # Rust integration, golden reports, E2E
  docs/                      # SDD, user docs, ADRs
  research/                  # candidate evaluation, raw evidence
  .github/                   # CI examples, templates, release jobs
```

No placeholder Rust project is required before the research gates; this is the intended layout, not existing implementation.

## 6. Git input contract

Default input is a local repository. The CLI accepts a repo path, base ref and head ref, resolves immutable commit SHAs and records both the requested and actual comparison refs. PR mode uses `merge-base(base, head)` to compare the contribution against its common ancestor; direct mode compares the two requested snapshots. CI must pass the actual PR head, not silently analyze a synthetic merge commit. Shallow history without a merge base must return a diagnostic and remediation, not compare arbitrary commits. No automatic fetch by default. Known limitation of PR mode: callers or code added to the base branch after the merge-base are not part of either snapshot, so the report does not show interactions with them (semantic merge conflicts); the report must state the merge-base SHA so reviewers can see this.

Read committed tree/blob objects rather than checking out or changing branches. Do not execute Git hooks, filters or external diff programs. Use argument-vector subprocess APIs with validated refs, not shell interpolation. No symlink following outside the tree, no submodule traversal, no Git LFS hydration. Include added/deleted/renamed files; renames are hints, not proof of callable identity. Non-Python files may be inventoried but are not semantically analyzed in V1. Source roots and excludes are explicit. Parse failures, unsupported encodings or file caps must appear in completeness diagnostics. No implicit scanning of untracked files or local working-tree edits; future working-tree mode is separate.

## 7. Static analysis design

### 7.1 Index and changed-symbol detection

Build a module index from repo-relative path and configured source roots; parse both snapshots separately. Collect callable identity, parent scope, signature, default expressions, decorators, source span and syntax fingerprint. Compare qualified identities first, then unique structural matches for moved/renamed symbols only when defensible. Exclude mere whitespace/comments from structural-change highlighting when parser normalization is safe; preserve docstrings, default expressions and decorators as potentially meaningful. Module-level changes or class state changes not attributable to a callable are reported separately, not discarded.

### 7.2 Symbol and call resolution

Resolve lexical scopes, imports and aliases, relative imports, module-qualified functions, basic methods (`self` and statically known receiver class), and argument binding where the candidate engine supports it. Use a stable qualified identity rather than matching only by function name. Method overrides, inheritance, polymorphic receivers, decorators, higher-order callbacks, monkey patching, dynamic imports and DI may create candidate sets or unresolved callsites. Represent candidates and reasons explicitly; never choose an arbitrary target. Third-party imports without source are external boundaries. The static call graph does not prove that a call executes for all inputs.

`CALLS` edges run from caller to callee with callsite evidence. Reverse traversal from the changed callable finds direct and transitive callers. Maintain visited nodes and strongly connected components or cycle markers to terminate recursion. Keep distance and representative path(s) without enumerating every possible path. Build graphs independently for base/head; union matched edges for comparison. A removed edge must remain inspectable in base mode.

### 7.3 Value and control flow

Track definitions and uses of local variables in supported straight-line and branch code, actual argument to formal parameter binding, returned expressions to callsites, assignments, comparisons, and return values to further consumers. At control-flow joins maintain candidate reaching definitions and conditions rather than silently selecting the last textual assignment. Track control dependence for predicates affected by changed data and downstream assignments/returns controlled by those predicates. For local calls, combine per-function summaries and propagate through callsites with bounded context sensitivity; record when context merging reduces precision.

Maintain data and control edges separately from call edges. A caller that ignores a return is still impacted at call-relationship level but has no proven value flow from that return. This does not prove absence of side effects. Unknown writes, mutable aliasing, unresolved return provenance and external effects terminate precise propagation or produce a possible effect boundary. Basic object attributes can be tracked only when receiver identity and alias assumptions are supported. Do not claim general heap analysis.

Algorithm (conceptual):

1. Seed each snapshot with changed callable and changed expressions/returns; include changed call edges when detected.
2. Reverse CALLS traversal produces call-impact scope.
3. Forward DEF_USE, ARG_TO_PARAM, RETURN_TO_CALL and CONTROL_DEP traversal produces value/control scope.
4. Identify observable nodes: returns, predicates, calls across external boundaries, and known writes; mark effects as possible unless modeled.
5. Backward slice from selected observable node/entrypoint gathers required inputs, definitions and side conditions, including dependencies outside the impacted call chain.
6. Bound traversal by explicit budgets; publish incomplete status, cut boundaries and counts where known. Do not silently truncate.

For performance, static index of the repository is allowed, but render and simulate only a selected subgraph. Large blast radius remains possible even for a small diff. Cycles and unsupported slices remain valid static report results.

### 7.4 Support matrix

This is what V1 set out to support. The evaluator has gone further since (loops, comprehensions, exceptions, generators, `async`, decorators, classes with inheritance and metaclasses, parts of the standard library); what it runs today is in [SIMULATION.md](SIMULATION.md).

| Construct | Static V1 target | Simulation V1 target |
|---|---|---|
| Local functions, module imports/aliases | Yes | Extracted supported local functions |
| Class methods, known receiver | Basic supported resolution | Only verified receiver/model subset; otherwise boundary |
| Positional/keyword arguments and defaults | Yes for supported signatures | Yes when mapped unambiguously |
| `*args`, `**kwargs`, complex unpacking | Possible/unresolved if not resolved | No unless validated |
| Local assignments, arithmetic, comparisons | Yes | Yes with Python semantics |
| `if/elif/else`, short circuit, return | Yes | Yes, preserve evaluation order |
| List/dict/attribute access | Basic static support | Explicitly supported value subset only |
| Loops, recursion, comprehensions | Call facts; flow may be incomplete | Deferred unless runtime and instrumentation pass caps |
| `try/except`, async, generators | Parse/call facts, limited CFG | Deferred for unsupported constructs |
| Reflection, dynamic dispatch, runtime decorators | Possible/unresolved | Unsupported |
| Filesystem, network, DB, ML inference, queues | Boundary/call evidence | Manual stub data only; no actual side effect |

Unsupported is not an error in the target code. It is a limitation of the analyzer, visible to the reviewer.

## 8. Graph and report data contract

### 8.1 Canonical model

The model is language-neutral, versioned and serialized independently from internal graph library indexes. Stable semantic IDs are deterministic within a snapshot. The ID scheme for symbols, callsites and expressions (for example qualified name + syntax path + occurrence index, never line numbers) is decided in an ADR during R0, because golden tests, cross-snapshot alignment and stub identity all depend on it; cross-snapshot alignment is a separate relation and must not depend on source line numbers alone. Keep original source locations for each revision. Proposed schema (finalize through an ADR before implementation):

```text
AnalysisReport
  schema_version, tool_version, analyzer_versions
  repository { optional_display_name, optional_remote }
  comparison { requested_base, requested_head, base_sha, head_sha, mode }
  snapshots { before: SnapshotGraph, after: SnapshotGraph }
  matches[] { before_id?, after_id?, status, method, evidence[] }
  changed_symbols[], impacts[], diagnostics[]
  scenario_specs[], scenario_runs[]
  completeness { static_status, reasons[], notes[], flow { functions, followed }, before, after }

Node
  id, kind, language, symbol_id?, qualified_name?, expression?
  source { path, start_line, start_column, end_line, end_column }
  resolution, evidence[], metadata

Edge
  id, from, to, kind, resolution, evidence[], callsite_id?

ScenarioSpec
  id, entrypoints { before?, after? }, input_bindings[], stub_bindings[]
  selected_outputs[], input_constraints[], unsupported_reasons[]

ScenarioRun
  scenario_id, scenario_revision, input_digest
  before { status, cells[], diagnostics[] }
  after  { status, cells[], diagnostics[] }
  comparisons[], assumption_summary[]

Exploration (one per function, `--explore`)
  entry, skipped?, same_code, dimensions[], notes[], counts { same, same_error, output_changed,
  error_changed, branch_changed, outside_changed, unknown, external }
  cases[] { inputs, stubs, then_call?, before, after, difference?, confidence?, confidence_reason? }
```

This is the shape, not the contract: the exact fields are in [`schema/analysis.schema.json`](schema/analysis.schema.json).

Coordinates use repository-relative UTF-8 paths, one-based line/column positions with explicitly specified column encoding (recommend UTF-8 byte columns in the canonical contract; translate for UI), end-exclusive ranges. Paths and spans identify exact SHA via owning snapshot. If a parser cannot supply reliable location, mark it unavailable rather than guessing. Avoid absolute workstation paths and remote credentials.

### 8.2 Node and edge semantics

| Kind | Meaning/direction |
|---|---|
| `FUNCTION`, `PARAMETER`, `CALLSITE`, `EXPRESSION` | Callable, argument definition, call occurrence, value computation |
| `CONDITION`, `RETURN`, `EXTERNAL`, `EFFECT` | Predicate, return, boundary, possible observable write/effect |
| `CALLS` | Caller to callee (traverse backwards for caller impact) |
| `ARG_TO_PARAM` | Actual argument expression to formal parameter |
| `DEF_USE` | Definition/value producer to consuming expression |
| `RETURN_TO_CALL` | Returned value to receiving callsite expression |
| `CONTROL_DEP` | Predicate to conditionally executed node |
| `EXTERNAL_EFFECT` | Operation to external/observable boundary; no effect guarantee |

Resolution is `RESOLVED`, `POSSIBLE`, `UNRESOLVED`; `RESOLVED` means a supported static resolution, not an exhaustive proof of runtime reachability. Evidence includes source spans, analysis method and diagnostic IDs. External is a node kind, not synonymous with unresolved. An edge may be an external call with a known target name but unknown behavior.

Change status (`ADDED`, `REMOVED`, `MODIFIED`, `UNCHANGED`, `AMBIGUOUS`) is distinct from impact status (`DIRECT`, `TRANSITIVE`, `NONE`, `UNKNOWN`) and observed value status. A changed node can be unexecuted in a scenario; an unchanged node can receive a changed value. These are separate UI dimensions.

### 8.3 Example JSON fragment (illustrative, not final schema)

```json
{
  "schema_version": "1.0",
  "comparison": {"mode": "merge-base", "base_sha": "<sha>", "head_sha": "<sha>"},
  "matches": [{"before_id": "b:pricing.discount", "after_id": "h:pricing.discount", "status": "MODIFIED", "method": "qualified_name"}],
  "impact": [{"symbol_id": "h:orders.create_order", "distance": 2, "kind": "TRANSITIVE", "resolution": "RESOLVED"}],
  "scenario_cell": {"node_id": "h:orders.shipping", "status": "VALUE", "value": {"type": "int", "data": "0"}, "provenance": "COMPUTED"}
}
```

Public schema must include machine validation (JSON Schema), deterministic ordering, tests for round-trip and backward-compatible additive changes within major version. Large integers and special floats must not silently lose precision through JS Number; use tagged representation or mark unsupported. Distinguish `None`, empty containers, missing data and unknown.

## 9. Interactive simulation design

### 9.1 User model

The user chooses a changed callable and a downstream observable entrypoint (e.g. checkout). The static graph is available even when no executable slice is possible. The scenario builder identifies shared inputs, version-specific inputs, supported defaults and external boundary values. Numeric sliders are UI conveniences; they do not imply a valid domain absent source constraints. Use numeric fields with optional slider bounds supplied by validated constraints or the user. Support bool toggles, string fields, known enum/literal selectors, optional null, and structured JSON inputs. Unsupported types are explained.

### 9.2 Paired evaluation contract

- Bind shared inputs identically across revisions. New or removed parameters must be visible; use actual default where supported or require explicit version-specific mapping. Never invent default values.
- External operations are replaced with explicit fixture-like data, not invoked. Stub identity includes callsite plus occurrence and argument mapping where supported. Common stubs are shared by default, but differing arguments or unmatched calls must be flagged; an explicit override is an assumption, not an observed external response.
- Build a supported executable slice with all dependencies needed for the selected path. Reject unsupported semantics or require a deliberate boundary override; do not drop a statement that could affect output. Preserve evaluation order, short-circuit, assignment behavior and branch choices. If instrumentation is required, demonstrate equivalence against trusted CPython fixtures.
- R1 evaluates two candidates head-to-head: the OSS Monty runtime and a bounded subset evaluator over the Ruff AST owned by this project. Monty must pass native/WASM, API, security and semantic tests and needs instrumentation to expose intermediate values; the subset evaluator produces traces natively but must match CPython on every supported construct. Neither is a guarantee; the choice is made in ADR 0002 on R1 evidence. Other runtimes are fallbacks requiring ADR. No generic transpilation to raw JavaScript, no host Python `eval`, `exec` or import of target code.
- Run each version in a fresh isolated runtime; no persistent side effects. Compare corresponding trace nodes by identity/alignment and occurrence. Emit new/removed branch or trace events separately from value differences.
- Recompute both versions after input changes, cancel stale work and tag results with scenario revision. Never display old values as current while computing a new scenario.

### 9.3 Status and comparison

| Cell status | Meaning |
|---|---|
| `VALUE` | Successfully evaluated under explicit inputs/assumptions |
| `UNKNOWN` | Missing input, unsupported expression, unresolved target or budget prevented result |
| `ERROR` | Supported execution raised an exception or runtime error; distinguish from analyzer failure |
| `NOT_EXECUTED` | Branch not taken in this particular scenario |

A value has typed payload, provenance `INPUT`, `STUB`, `COMPUTED`, and source identity. Unknown predicate blocks dependent execution; independent computable values may remain valid. Compare values only when both cells are valid and compatible. Status differences (value vs error, executed vs not executed) are first-class. Comparison output: `SAME`, `DIFFERENT`, `NOT_COMPARABLE`. Float comparison policy: the product compares values exactly and reports any difference, however small, as `DIFFERENT`. Tolerances are allowed only in test assertions against trusted fixtures, where each tolerance is written explicitly in the test; they never change what the report shows. Report assumptions and completeness alongside each result. A scenario may have equal final outputs and different trace paths; show both, never label it globally safe.

### 9.4 Browser/offline implementation

Preferred architecture is a compiled UI plus embedded WASM runtime or strictly supported serialized slice evaluator running inside a dedicated Web Worker. Bundle assets and code data into one HTML; no CDN, fetch of source files, or remote API. Browser worker isolation is not an OS sandbox: no host capabilities must be exposed, resource limits and termination must be tested. Verify `file://` compatibility across supported browsers. If single-file WASM is infeasible, propose an ADR for a bounded portable offline evaluator or optional loopback-only CLI runtime with explicit user approval; do not silently remove sliders or introduce a persistent server. Static report remains usable if simulation is unavailable.

## 10. User experience and report requirements

Desktop layout: left panel for changed callables and filters; central graph with zoom/pan, collapse/expand and impact paths; right inspector with old/new source snippets, inputs, outputs, conditions and evidence; scenario panel with shared and per-version fields. Narrow screens stack panels. The existing `prototype/report.html` is a hand-authored UX reference, not a generated report.

| Feature | Acceptance behavior |
|---|---|
| Select changed method | Graph focuses on affected nodes; lists direct/transitive callers |
| Before / Compare / After | Toggle graph topology and source/trace values per revision |
| Node inspector | Click node, show qualified identity, paths, source spans, diff, evidence and diagnostics |
| Scenario inputs | Change numeric/boolean values and recompute both supported slices |
| Boundary inspector | Show external dependency, explicit stub, call arguments and assumptions |
| Branch visualization | Show condition text, evaluated value, chosen/not-chosen branch |
| Changes filter | Separate code change, impact, value change and unknown; do not hide critical unknowns |
| Large graph | Default focused subgraph, expandable neighborhoods, path search, visible truncation |
| Scenario portability | Export/import typed JSON; validate commit and schema compatibility; no auto-execution on import |
| Offline | HTML opens with no network and retains analysis; unsupported simulation explained |
| Accessibility | Keyboard-operable controls, labels, readable contrast, color-independent state indicators |

Colors supplement labels: added/removed/modified code, impacted unchanged nodes, value difference and unknown use distinct legend/symbols. Show a summary of unresolved counts, parse failures and scenario limitations. A report contains source snippets and potentially confidential values; warn before sharing or upload. Do not include entire repository contents by default.

## 11. CLI, configuration and artifacts

Commands are proposed interface contracts; not runnable until corresponding milestones.

```bash
ripplediff analyze --repo . --base origin/main --head HEAD --out ./ripplediff-report --open
ripplediff analyze --repo . --base a1b2c3 --head d4e5f6 --comparison direct --out ./report
ripplediff analyze --base origin/main --head HEAD --symbol shop.pricing.calculate_discount
ripplediff --version
```

Optional CLI flags: `--comparison merge-base|direct`, `--config`, `--symbol`, `--out`, `--open`, `--no-source-snippets` (static summaries only if simulation/source inspection cannot operate without code), `--max-nodes`, `--format`. Avoid exposing many flags before they have a use case. Default analysis does not execute any target code; simulation occurs only after explicit UI action. CLI works without installing target project dependencies. Git executable is a documented prerequisite if Git CLI backend selected.

Illustrative config, safe options only:

```toml
[analysis]
source_roots = ["src", "."]
exclude = ["vendor/**", "generated/**"]
max_graph_nodes = 100000

[report]
include_source_snippets = true
initial_visible_nodes = 100

[simulation]
enabled = true
max_duration_ms = 500
max_trace_events = 10000
```

Config from a target PR must not override trusted limits or enable host/network capabilities. CLI and trusted local config have priority; hard security limits remain non-negotiable. Config keys and defaults become stable only after implementation. Suggested exit codes: 0 report generated (may be partial), 2 invalid args/repository/refs, 3 fatal analysis failure, 4 report generation failure; a `--strict` flag returns a distinct non-zero code (proposed 5) when the analysis is incomplete, so CI can tell "nothing found" from "could not analyze". Do not equate success exit status with PR safety. Diagnostics written separately from machine-readable stdout.

```text
ripplediff-report/
  analysis.json     # canonical model
  report.html       # interactive offline report
  summary.md        # compact Markdown + Mermaid
  verify-prompt.md  # findings and code as a prompt for a second check by an LLM
```

Output directory must not overwrite unrelated files without explicit permission. Exact SHAs, tool versions and completeness recorded in all relevant artifacts. No server or database. JSON may carry necessary slice/source payload only for selected scopes; document size/privacy trade-offs.

## 12. Pull request and CI integration

The same CLI and report run locally and in existing CI. V1 does not require a GitHub App or centrally hosted service. Ship reviewed examples for GitHub Actions and Jenkins after the CLI exists; do not ship fake workflows that appear to work before implementation.

GitHub Actions analysis workflow: trigger on `pull_request`, use immutable base and head, fetch enough history for merge-base, install a pinned trusted release, run with read-only permissions and no target secrets, upload report artifacts, and write a compact Markdown summary to the job summary. Render a bounded Mermaid diagram with sanitized node labels. An artifact generally requires download/extraction and opening `report.html`; arbitrary JavaScript cannot run inside a PR comment. A sticky PR comment is optional where permissions allow; for fork PRs use the read-only summary/artifact path. Any later privileged publisher must validate bounded structured data and exact PR/head identity, and must never execute or render untrusted artifact scripts with elevated privileges. Do not use `pull_request_target` to run untrusted code. Document self-hosted runner isolation requirements. No public GitHub Pages publication by default, particularly for private source.

Jenkins: use an existing isolated pipeline stage, archive the HTML/JSON/Markdown with repository-appropriate access controls, expose the build artifact link in the PR status. No dependency installation for the target service. Jenkins content security policy may prevent inline JS preview; download/open the HTML instead of weakening instance-wide security.

Sample PR summary shape (not actual analysis):

```markdown
### RippleDiff — Change Impact
Base: <sha> | Head: <sha>
Changed callables: 1 | Direct callers: 2 | Transitive callers: 2
Analysis completeness: partial (1 external boundary)
- pricing.calculate_discount: return expression changed
- orders.create_order: shipping predicate depends on changed value
- audit.audit_discount: call relationship, no proven return-value dependency

[Download interactive report](<authorized CI artifact URL>)
Static impact is not a verification of production behavior.
```

The tool should not automatically post comments, merge, or mutate the repository. CI policy enforcement and comments belong to explicit integrations. Refresh summary on new head SHA, mark old artifacts as tied to their original revision, never use stale report as current proof.

## 13. Reuse strategy and architecture decision gates

The project begins with research, not implementation of a new compiler. Detailed candidate inventory: `research/REUSE.md`. Candidate descriptions are documentation-level evidence, not benchmark results. Upstream revisions and licenses must be inspected and pinned in R0/R1.

| Need | First candidate | Alternative / reference | Ownership decision |
|---|---|---|---|
| Git object reading | Git CLI | gix | Reuse existing tool; small wrapper |
| Python parser | Ruff parser | Tree-sitter Python | Reuse; choose compatible engine revisions |
| Call graph | pycg-rs | PyCG, repomap, type/reference index | Benchmark; avoid writing resolver prematurely |
| CFG | pycfg-rs | Google python-graphs, Joern | Benchmark; adapter with callsite evidence |
| Data flow / slicing | PySpector | Joern, CodeQL as reference, Microsoft program analysis | Check general def-use vs security-only taint; implement missing subset only |
| Structural matching | Qualified identity | Difftastic, GumTree | Start small; reuse if suitable APIs and licenses |
| Simulation | OSS Pydantic Monty **and** bounded Ruff-AST subset evaluator (equal candidates) | RustPython or other isolated runtime | Head-to-head in R1 on oracle agreement, trace fidelity, security, browser size; no general-purpose interpreter |
| Behavioral comparison | CrossHair, ChangeGuard | Trusted CPython oracle | Research/reference, not default production runtime |
| Graph UI | React Flow | Cytoscape.js if compelling | Reuse; layout via Dagre or ELK if needed |
| Packaging | Maturin bin wheels | Standalone GitHub release archives | Reuse |
| Graph storage/traversal | petgraph | Standard Rust collections | In-memory; no DB |

Likely proprietary-to-project implementation (open-source code, not proprietary licensing): canonical graph schema, source evidence adapters, alignment of both graphs, impact-focused slice selection, scenario binding, trace alignment, value/status comparisons, portable review UX. For each, inspect existing implementations and their licenses before writing. If an existing complete project satisfies the target, consider a contribution or fork rather than a new product. Do not equate feature similarity with reusable library API.

R0: run candidate tools against annotated fixtures, compare expected and actual edges, inspect uncertainty behavior, assess licensing, active maintenance, API/export formats, dependency tree and integration cost. R1: isolate simulator with trusted fixtures; compare values, branches, short-circuit, exceptions and resource behavior against CPython; check browser embedding and unsupported semantics. Record exact commit/version, commands, output and reproducible logs. First step of R0: check whether pycg-rs, pycfg-rs and Ruff use compatible `ruff_python_parser` revisions (consistent AST and spans), and record that Ruff crates are git dependencies, which rules out publishing to crates.io / `cargo install` while they are used. A failed toolchain/network dependency is `NOT RUN`, not a zero score or pass.

Decision rubric: correctness and evidence quality are hard gates; security and redistribution compatibility are hard gates; then prefer integration stability, size, build portability and maintenance burden. Choose integrate, wrap, fork (with notices), or reject in an ADR. Use one Rust package and simple internal adapter interfaces; no dynamic plugin ABI. Choose the simulator between Monty and the bounded subset evaluator on R1 evidence; if neither is safe and correct, stop release and revisit scope with owner rather than quietly substituting a static-only product.

## 14. Security, privacy and threat model

Threat actors: malicious PR author, malformed repository input, compromised dependencies, hostile report data, accidental disclosure by reviewers. Trust boundary: tool binary and validated trusted configuration vs all target source, commit messages, paths, report strings and scenario JSON. The analyzed project is data, not instructions.

| Threat | Required control |
|---|---|
| Source executes during analysis | No target import, hooks, build, package installation or Python execution in static mode |
| Sandbox escapes or arbitrary effects | Deny mounts, host callbacks with ambient authority, subprocess, network, filesystem, environment, secret/clock access; only explicit deterministic stub data; separate worker and resource caps |
| DoS by parsing or graph explosion | Bounds on file size, nesting, nodes, edges, recursion, analysis wall time; graceful partial report |
| DoS during simulation | Bounded time/memory/steps/trace events and input size, cancellable worker; visible budget diagnostic |
| HTML/JS injection | Source and scenario treated as text, safe embedding/escaping, no raw eval/Function, sanitize Markdown/Mermaid, no arbitrary URLs, CSP where compatible, no remote scripts |
| Git/path injection | Argument-vector calls, verified refs, no shell evaluation, immutable blobs, no traversal or symlink dereference |
| Secret/source leakage | No telemetry, no automatic upload, relative paths, source minimization, sanitized remotes and logs, warning that reports contain code/values |
| CI supply-chain / fork PR privilege | Pin trusted releases/actions, least privilege, read-only fork workflow, separate publisher if needed, no execution of untrusted artifact scripts in privileged context |
| Dependency license/security drift | Lockfiles, license allowlist after approval, vulnerability checks, notices/SBOM, manual release approval |

Monty security is conditional on host configuration and version. It is not an unconditional sandbox guarantee; explicit external callbacks can execute with host authority. Never supply unrestricted callbacks or mounts. The browser worker is useful for isolation and cancellation but is not a substitute for an OS isolation boundary for native untrusted execution. Verify limits rather than assuming they work. No arbitrary target module execution in the analyst's environment.

No mandatory telemetry, accounts, tracking or network. Privacy claim is local by default, not that every CI artifact is local. Document retention/access controls for reports in user-selected CI. Secret detection is not guaranteed; code snippets may contain credentials. A source-minimal mode reduces exposure at the cost of inspection/simulation capability. Scenario export must not silently include secrets or unnecessary source. Disable any auto-fetch/update checks by default.

## 15. Nonfunctional requirements and scaling

| ID | Target (to validate, not measured) |
|---|---|
| N01 | Identical committed inputs and tool/config version produce deterministic graph IDs, order and analysis results (excluding explicit timing metadata) |
| N02 | Analyze 10k, 100k and 1M lines in benchmark corpus; record cold wall time, RSS, edges, parse coverage and unresolved counts |
| N03 | Initial performance hypothesis: <=10s cold analysis at 100k lines on documented hardware; revise only with evidence |
| N04 | Small supported scenarios: p95 update <=200ms after initialization, measured with browser UI instrumentation |
| N05 | Initial focused graph ~100 visible nodes; explicit expansion, no silent truncation |
| N06 | Offline report usable in supported browsers with network disabled; no external asset requests |
| N07 | Clean wheel install without Rust/Node on claimed platforms; local Git prerequisite documented |
| N08 | All known unsupported constructs/failed parses appear as diagnostics; no claim of complete analysis where incomplete |
| N09 | Source links, code snippets and evidence correspond to actual compared SHAs |
| N10 | Clear contributor docs, automated tests and small reviewable changes |

Use full index for resolution but restrict graph expansion and scenario execution to requested scope. Shared immutable indexes and reuse of identical blobs are potential optimizations; incremental cache is not required in V1. Avoid full path enumeration and large all-pairs graph comparisons. Use deterministic traversal and cycle handling. Record maximum source sizes, graph budget, and actual completeness. Measure on synthetic and a permission-approved real repository; private source and its reports must not enter the public project. No throughput or recall claim until measurements exist.

## 16. Testing strategy and acceptance

Use annotated synthetic fixtures as independent ground truth for supported subsets. Rust unit tests for parser adapters, symbol identity, traversal, bindings, graph matching, serialization and error paths; integration tests use temporary Git histories with real commits, merge-base, deleted files and shallow failure; golden JSON reports with stable normalized ordering; differential tests compare trusted fixture slices against CPython oracle; browser Playwright tests in Chromium/Firefox with network blocked; wheel install and CLI smoke tests in clean matrix. Security tests use harmless synthetic adversarial data and denied capabilities. Do not run arbitrary target code to validate static analysis.

| ID | Release acceptance test |
|---|---|
| A01 | Exact expected direct/transitive callers for checkout; unrelated same-name function absent |
| A02 | Alias import, relative import, basic methods and supported argument binding pass annotated fixtures; unresolved targets explicit |
| A03 | Changed return value reaches subtotal, shipping predicate and final return; ignored-return caller shown separately |
| A04 | Base/head union displays added/removed call edges, symbols and conditions; unchanged impacted code is not falsely marked modified |
| A05 | Four checkout oracle scenarios match expected intermediate and final values; 30% case shows equal final but different branch |
| A06 | New required/default parameter, missing stub, unknown predicate, short-circuit, exception and branch-not-executed status handled without fabricated values |
| A07 | Cycles, syntax errors, file caps and graph truncation terminate and show partial status |
| A08 | Each node/edge has source evidence or a diagnostic; deterministic repeated runs on identical inputs |
| A09 | Offline interactive report: select changed symbol, inspect source, expand graph, move sliders, compare values, import/export scenario, no network |
| A10 | Malicious HTML/source strings displayed as inert text; evaluator denies unapproved effects and enforces resource limits |
| A11 | Local and CI report format parity; PR summary includes exact head and artifact link; fork workflow read-only |
| A12 | Tested platform wheels and binary releases install/run without compiler; no target dependency installation |
| A13 | License/notice/SBOM audit completed, README and contributor/security docs accurate, real pilot feedback reviewed |

Evaluate graph precision and recall on annotated expected edges separately for resolved and possible links; report false positives, misses and unresolved counts, not just percentages. Target 100% exact supported synthetic fixture edges, not an unsupported claim for arbitrary projects. Compare output, intermediate trace, branch outcomes and execution status against oracle. Track scenario latency, analysis time and peak memory. A regression fixture should fail before a bug fix and pass afterward where feasible. The full fixture backlog is in `docs/TEST_PLAN.md`.

## 17. Open-source and distribution design

Open-source is a product requirement, not an optional future business tier. The project is developed publicly from day one. Every change must be checked for private material and third-party redistribution obligations before it is committed. Public development does not authorize publication of package releases or private analyzed reports. All V1 core functionality is available without subscription or API key. License: Apache-2.0, approved by the maintainer (see `LICENSE`); dependency review remains required before release. Copyright holder: Yurii Abramenko (confirmed by the maintainer). Before release: LICENSE, required NOTICE/attribution, third-party license inventory, contributor guide, code of conduct, security reporting route, changelog, issue/PR templates and dependency policy. Do not copy or vendor unverified code. Record transitive Rust/npm/runtime and embedded asset licenses. Use cargo-deny and suitable frontend audit/SBOM tools; their outputs are evidence, not legal clearance. Do not use restrictive/commercial components as required dependencies without compatible rights and owner approval.

Proposed install:

```bash
pip install ripplediff
ripplediff --version
ripplediff analyze --base origin/main --head HEAD --open
```

This command is illustrative until publication; RippleDiff is a proposed name; a preliminary web search found no exact competing developer tool, but registry checks could not be completed. Maturin `bindings = "bin"` packages the Rust CLI into platform wheels, with executable available on PATH in the installed environment. Bundle frontend assets at build time, not user install time. Target Linux x86_64 and arm64, macOS x86_64 and arm64, Windows x86_64; claim only built/tested variants and compatible OS/Python tags. Standalone release archives are an alternative to pip. Cargo install / Homebrew may be added later if build/release maintenance supports them. No auto-publishing. Use locked builds, artifact hashes, CI smoke tests, versioned schema and release notes. Pin public dependency versions and document minimum supported Rust version after selecting engines.

## 18. Roadmap, deliverables and review gates

| Milestone | Deliverable | Gate |
|---|---|---|
| R0 | Candidate comparison + annotated fixture metrics + ADR | Reproducible evidence; choose graph/parser approach |
| R1 | Paired simulation spike + trace + security/offline feasibility ADR | Oracle agreement, no forbidden effects; choose evaluator |
| v0.1 | Rust CLI with immutable snapshots and call impact | Exact supported caller fixtures |
| v0.2 | Data/control graph + before/after alignment | Correct branch dependency, unknowns and deletion handling |
| v0.3 | Scenario engine + bounded simulation | All supported intermediate/final oracle cases |
| v0.4 | Portable interactive HTML + inspector | Offline browser E2E, no stale results |
| v0.5 | Packaging, JSON/Markdown/CI examples, OSS release hygiene | Install smoke, security and license review |
| v0.9 | Real-world pilot and regression corpus | Reviewed misses, performance, usability; no confidential data in public repo |
| v1.0 | Stable public release | A01–A13 satisfied, the run on 10,000 new pull requests by field ([TODO.md](../TODO.md)), user approval for publishing |

All IDs are roadmap targets, not released versions. Gate failure must generate a blocker/ADR and remediation; do not implement later stages around an unvalidated dependency. Use small PRs, each with acceptance criteria and independent evidence. Maintain design decisions in `docs/adr/`. No dates or guarantees until measured. Research code can be disposable; production code must follow chosen ADRs.

## 19. Open decisions and risks

| Decision/risk | Current status | Resolution |
|---|---|---|
| pycg/pycfg resolution accuracy and API compatibility | Resolved: PyCG ([ADR 0001](adr/0001-engine-selection.md)) | Calls it loses are looked for by the object they are made on ([ADR 0005](adr/0005-object-references.md)) |
| General interprocedural def-use and slicing reuse | Resolved: own value flow | Fuzzed against CPython (`scripts/fuzz/flows.py`) |
| Simulator choice: Monty trace fidelity and browser file:// packaging vs bounded subset evaluator | Resolved: the subset evaluator ([ADR 0002](adr/0002-simulation-runtime.md)) | Checked against CPython case by case and by fuzzing |
| Dynamic Python dispatch, effects and class state | Inherent limits | Explicit possible/unresolved, bounded supported subset |
| High-degree shared method produces huge impact | Inherent | Focused graph, budgets, expansion, diagnostics |
| Name availability | Resolved: `ripplediff` on PyPI since 0.5.0 ([NAMING.md](NAMING.md)) | - |
| OSS license/copyright | Apache-2.0 approved; copyright holder Yurii Abramenko (NOTICE) | Dependency audit done (cargo-deny); NOTICE added |
| Platform compatibility and speed | CI builds and runs on Linux, macOS and Windows; speed measured on the pilot commits ([PILOT.md](PILOT.md)) | A benchmark on documented hardware is open |
| Confidential source in report | Material risk | Local defaults, source minimization, authorized artifacts only |
| External stub differing across revisions | Comparability risk | Explicit assumption mapping and callsite/argument evidence |

If a major trade-off would change the product's core (offline simulation, Rust-first, open source, Python scope), ask the maintainer via ADR before adopting it. Do not silently reduce V1 to a call graph tool. Do not implement other language adapters until Python V1 is validated. Common graph types must not pretend that all languages share Python operator or dispatch semantics.

## 20. Starting point: R0

Prerequisites: this SDD, `research/REUSE.md`, `docs/TEST_PLAN.md` and `docs/ROADMAP.md`. Work begins with R0 only: establish toolchain, run the trusted oracle, pin candidates and compare raw outputs against expected edges. R1 follows only with documented candidate suitability (or explicit alternative), and may use a disposable sandbox prototype. Record actual commands, versions, outputs, failures, gaps and proposed ADRs. Publishing a package, merging or deploying requires explicit maintainer authorization. No full analyzer yet. Discovery ends with a proposal for the smallest next vertical slice, submitted for review.

## 21. Upstream reference register

Documentation checked on 2026-11-29; third-party engines have not yet been executed locally. More candidates and evaluation protocol in `research/REUSE.md`.

- pycg-rs: https://github.com/nwyin/pycg-rs
- pycfg-rs: https://github.com/nwyin/pycfg-rs
- Ruff: https://github.com/astral-sh/ruff
- Monty OSS: https://github.com/pydantic/monty ; core: https://github.com/pydantic/monty/tree/main/crates/monty ; security: https://github.com/pydantic/monty/blob/main/docs/security.md
- PyCG: https://github.com/vitsalis/PyCG
- Joern slicing: https://docs.joern.io/cpg-slicing/
- CrossHair: https://crosshair.readthedocs.io/en/latest/diff_behavior.html
- Maturin bin bindings: https://www.maturin.rs/bindings
- React Flow: https://reactflow.dev/
- GitHub Actions security: https://docs.github.com/en/actions/reference/security/secure-use ; https://docs.github.com/en/actions/reference/security/securely-using-pull_request_target

End of SDD. This document is the design baseline; ADRs and owner-approved changes supersede specific decisions explicitly, not by accidental implementation drift.
