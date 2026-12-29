# Roadmap and decision gates

No dates or performance claims until measured. Deliver small vertical slices, not a large rewrite.

| ID | Priority | Work | Exit gate |
|---|---|---|---|
| R0 | P0 | Verify toolchain, check parser revision compatibility, ADR for stable node IDs, pin candidates, license audit, run checkout fixture on pycg-rs/pycfg-rs and one alternative | raw results, reproducible commands, ADR choose integrate/fork/reject |
| R1 | P0 (after R0 review) | Simulator spike, Monty vs bounded Ruff-AST subset evaluator: local functions, manual stubs, intermediate trace, denied capabilities, browser offline bundle | oracle agreement, resource caps, unsupported status; choose simulator in ADR 0002 |
| V1-1 | P0 | Rust CLI Git snapshots + changed symbol + call graph | fixtures and evidence, no target runtime |
| V1-2 | P0 | Def-use and control dependencies, direct/transitive impacts, before/after alignment | branch dependency found, unrelated same-name excluded, unknowns explicit |
| V1-3 | P0 | Scenario/slice and paired simulation using selected runtime | intermediate and final values match oracle on supported cases |
| V1-4 | P0 | Offline HTML: graph, source inspector, input controls, compare mode | browser E2E with network blocked and no eval; graph expansion |
| V1-5 | P0 | JSON, Markdown/Mermaid, artifact integration, Maturin wheels | local/CI parity, package install smoke; open-source docs, license and security audit; no publishing without approval |
| V1-6 | P0 | Pilot with user-selected real Python repository, read-only | collect real misses, responsiveness, reviewer feedback; private source stays private; decide release |

## Status (2026-12-29)

| ID | Status |
|---|---|
| R0 | Done: PyCG 2.0 selected (ADR 0001), node ids (ADR 0003); `research/r0/REPORT.md` |
| R1 | Done: bounded Ruff-AST evaluator for V1 (ADR 0002, accepted); `research/r1/REPORT.md` |
| V1-1 (v0.1) | Implemented: CLI, snapshots, changed symbols, call graph, caller impact, `analysis.json` with schema; A01 passes. First real-code run: `pip/_internal` (154 files, 34k lines) in 1.8 s |
| V1-2 (v0.2) | Implemented: intraprocedural def-use and control dependence, slot-aware argument binding, return and implicit-call linking, per-caller value flow (PROVEN/NONE/UNKNOWN), snapshot alignment and call changes; A03 and A04 pass. On `pip/_internal`, one changed helper with 208 callers: the value reaches 58, 95 do not use it, 55 are not fully modeled; 3.3 s |
| V1-3 (v0.3) | Implemented: production evaluator (ADR 0002) with unknown propagation, scenario files and template, per-version input binding with literal defaults, stubs with call records, cells keyed by flow node ids with VALUE/UNKNOWN/ERROR/NOT_EXECUTED, paired comparison and assumptions; A05 and A06 pass; CPython differential test |
| V1-4 (v0.4) | Implemented: offline report.html (React + React Flow + dagre, CSP, inert embedding), focused graph with Before/Compare/After, inspector with source and evidence, scenario editor with wasm simulation in a worker and revision tags, comparison table, sweep with branch/output case filters, import/export; slice bundles; `--graph scope|full`. Browser E2E in Chromium from file:// with the network blocked checks equality with native runs, stale results, filters, import/export and inert hostile strings. Firefox not run here | Change sets: independent changes (no shared callers or value flow) are grouped separately, with an overview page and one linkable page per set (schema 0.4) |
| V1-5 (v0.5) | Implemented: summary.md with sanitized Mermaid per change set, `--artifact-url`, `--strict`; GitHub Actions and Jenkins examples; repository CI (fmt, clippy for both feature sets, tests incl. browser E2E, cargo-deny, asset freshness); Maturin wheel (built and smoke-tested on Linux x86_64 here) and a manual multi-platform release build without publishing; reproducible assets without local paths; CONTRIBUTING, SECURITY, CODE_OF_CONDUCT, CHANGELOG, NOTICE, templates, deny.toml. Exploration (schema 0.5): `--explore` and the report button generate and run cases for all functions in a change set; callees in impacts; pipeline fixture with an intermediate change. str values and Enum members in the evaluator, scenarios, exploration and editor (orders fixture). Pilots on 14 open-source projects (docs/PILOT.md); release preparation (docs/RELEASING.md, trusted publishing behind an approved environment). Not done: publishing (awaits maintainer approval of name and version) |
| V1-6 (v0.6 to v0.9) | Done: pilots on up to 3,821 merged pull-request commits of 2,097 public projects, with the findings of each round checked against the code ([PILOT.md](PILOT.md)). In 0.9.0 75.0% of these reports are complete and 6.6% of the explored cases UNKNOWN (38.5% and 25.5% in 0.8.0) |
| v1.0 | In progress: the interface is fixed ([INTERFACE.md](INTERFACE.md), schema 1.0) and the version is set; three of the four parts of the run on 10,000 new pull requests chosen by field are done, with their problems fixed ([research/corpus](../research/corpus/README.md)). Left before the release: [TODO.md](../TODO.md) |

## Performance targets to validate (not measured)
Initial target: scan 10k/100k lines and then 1M synthetic lines; record cold wall-clock, RSS, graph size and unresolved counts. Aim for <= 10s for 100k lines on documented reference hardware, <= 200ms p95 scenario update for small supported slices; measure separately and revise based on results. Limit report initial view to ~100 nodes, allow explicit expansion. Report all truncation and incomplete analysis. No promise of linear complexity in arbitrary Python.

## Go/no-go
Do not proceed with an engine that silently invents targets or drops unresolved dependencies. If pycg/pycfg are not sufficient, test alternative before implementing minimal missing resolution. Monty and the bounded subset evaluator are compared head-to-head; if neither preserves traced semantics and works offline over file://, test another runtime; no raw Python/eval in browser. If graph UI products already meet most goals, consider extension rather than separate product (license and API permitting). Release remains manual.

## Release numbering
R0/R1 are research milestones. V1-1 through V1-6 correspond to pre-1.0 vertical slices (v0.1 through v0.9); v1.0 is the complete SDD acceptance gate and the gate in [TODO.md](../TODO.md): from then on the command line, the exit codes and the schema of `analysis.json` change incompatibly only with a new major version. The maintainer must approve each public release.
