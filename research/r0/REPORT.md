# R0 report: static analysis candidates

**Date:** 2026-11-29
**Scope:** R0 steps 1–3 from the roadmap: fixture as Git history, parser compatibility, candidate runs against annotated ground truth. Data-flow candidates (PySpector, Joern) and the stable-ID ADR are not covered yet (see [Not run](#not-run)).
**Reproduce:** `research/r0/run_r0.sh <work-dir>`. Raw outputs are in [`raw/`](raw/).

## Environment

| Item | Value |
|---|---|
| Machine | 4 vCPU Intel Xeon @ 2.10 GHz, 15 GB RAM, Linux 6.18 (cloud container) |
| Toolchains | Rust 1.97.0 (pycg-rs, pycfg-rs), Rust 1.100.0 (PyCG, pinned by its `rust-toolchain.toml`), Python 3.13.18, Git 2.43.0 |
| Ground truth | [`fixtures/checkout/expected.json`](../../fixtures/checkout/expected.json), [`probes/expected.json`](probes/expected.json) |

## Candidates

| Candidate | Revision | License | Activity | Parser |
|---|---|---|---|---|
| [pycg-rs](https://github.com/nwyin/pycg-rs) | `450609d9` (2026-03-27) | MIT | 95 commits, one author, 2026-03-09 → 2026-03-27, none since | Ruff git rev `359981b` |
| [pycfg-rs](https://github.com/nwyin/pycfg-rs) | `6eb76a89` (2026-03-27) | MIT | 45 commits, one author, same period | Ruff git rev `b0617e8a9c` |
| [PyCG 2.0](https://github.com/vitsalis/PyCG) (Rust engine) | `b9c8fdfc` (2026-11-29) | Apache-2.0 | 609 commits in 2026, active; ICSE 2021 tool, restarted in 2026 | Ruff crates.io `=0.0.22` |

PyCG 2.0 was not in the original reuse audit, which listed PyCG as the archived 2021 Python tool. Development restarted in 2026 as a Rust workspace (`pycg-syntax`, `pycg-solver`, `pycg-analysis`, …). Its README reports precision 0.936 / recall 0.884 on a 60-package hand-annotated macro-benchmark. We did not re-run that benchmark.

## Results

### Checkout fixture (both snapshots, identical results)

| Metric | pycg-rs | PyCG 2.0 |
|---|---|---|
| Expected call edges found | 6 / 6 | 6 / 6 |
| False positives | 1: `create_order → pricing.calculate_discount` | 0 |
| Forbidden edges (same-name function in `shop.other`) | 0 | 0 |
| Precision / recall | 0.857 / 1.0 | 1.0 / 1.0 |
| Callers of `calculate_discount` match expected (A01) | **no**: `create_order` reported as a direct caller | **yes** |
| Callsite location on each edge | no; diagnostics give the `def` line, not the callsite | yes: line, column, end |
| Builtin calls (`min`, `NotImplementedError`) | reported as unresolved | named as `<builtin>.*` |

Module-level import references that pycg-rs emits as `uses` edges (`shop.api → shop.orders.create_order`) are excluded from its score. They are references, not calls.

### Probe cases (`research/r0/probes`)

| Case | pycg-rs | PyCG 2.0 |
|---|---|---|
| Expected calls (8) | 6: misses `callback → target` (call through parameter) and `Base.describe → Child.price` (override) | 8 |
| Forbidden edges (3) | **2 present**: `top → leaf`, `pass_callback → target` | 0 |
| `getattr(obj, name)()` | nothing reported | unresolved, cause `computed name` |
| `importlib.import_module(m).run()` | nothing reported | unresolved, cause `no value` |
| `obj.total()` on a parameter with no caller | nothing reported | unresolved, cause `no value` |
| `diagnostics.approximations` for the invented edges | 0 | n/a |

**Root cause of pycg-rs false edges.** Its return-value propagation models "the result of calling `f`" as `f` itself. So a function that uses the return of `mid()`, which returns `leaf(x)`, gets a `uses` edge to `leaf`. Minimal reproduction: `def mid(x): return leaf(x)` / `def top(x): return mid(x)` gives `top → leaf`. No diagnostic is raised. This breaks the roadmap's go/no-go rule ("do not proceed with an engine that silently invents targets").

### Control flow (pycfg-rs)

`create_order` matches the expected CFG exactly: predicate `total > 75` at line 11, True → line 12, False → line 14, join at line 15. Limits found:

- Statements carry only `line` and source `text`; the library API (`Statement { line, text }`) does not expose AST nodes or text ranges, so mapping CFG nodes to data-flow facts requires re-parsing.
- Short-circuit conditions (`if a and b() or c`) are one block. The conditional evaluation of `b()` is not represented, but SDD §9.2 needs it to preserve evaluation order.
- It pins a different Ruff revision than pycg-rs (`b0617e8a9c` vs `359981b`), so the two cannot share one AST without forking one of them.

### Performance (indicative, one run, not a benchmark)

`pip/_internal` from pip 26.2.2: 154 files, 34,273 lines.

| Tool | Wall time | Output |
|---|---|---|
| PyCG 2.0 | 0.73 s | 7,998 callsites: 7,793 resolved, 205 unresolved with cause; 0 failed modules |
| pycg-rs | 0.15 s | 4,439 `uses` edges; 8,061 unresolved references, 136 ambiguous |

Peak RSS of both child processes stayed at or under 88 MB; the measurement method (`RUSAGE_CHILDREN`) does not separate the two. N03 (≤ 10 s at 100k lines) looks reachable for call-graph construction, but this is not a measurement against N02/N03.

### Build and packaging

| | pycg-rs | pycfg-rs | PyCG 2.0 |
|---|---|---|---|
| Release build from clean (`--locked`) | 86 s | 84 s | 39 s (shared registry cache already warm) |
| Binary size | 4.5 MB | 2.4 MB | 30 MB (embeds typeshed-derived stubs) |
| Rust deps in lockfile | 292 | 127 | 78 |
| Git dependencies | Ruff (blocks crates.io / `cargo install`) | Ruff (same) | none |
| Dependency licenses | permissive (one CDLA-Permissive-2.0: `webpki-root-certs`) | permissive | permissive; stub data from typeshed (Apache-2.0), needs NOTICE attribution |
| MSRV | edition 2024 | edition 2024 | Rust 1.100.0 pinned |

## Findings

1. **PyCG 2.0 passes every call-graph check we have.** It gives exact edges on the fixture, no forbidden edges, unresolved sites reported with a cause, and callsite spans that match the SDD evidence contract (§8.1). Its known limits (no flow-sensitive heap, no calling context, no runtime-built code) are documented and line up with SDD §7.4.
2. **pycg-rs fails the go/no-go rule.** It invents edges silently, misses override and callback targets, and has no callsite locations. Using it would mean rewriting its resolver. Rejecting it is cheaper.
3. **pycfg-rs is correct on simple branches but too thin to integrate.** It has no AST link, no short-circuit decomposition and a conflicting Ruff pin. The CFG we need is small (SDD §7.4: straight-line code, if/elif/else, short-circuit, return). We would build it on the same Ruff AST that PyCG parses, using pycfg-rs (MIT) as a reference.
4. **The parser should be the one PyCG uses.** `ruff_python_*` `=0.0.22` from crates.io. One AST for call graph, CFG, def-use and the subset evaluator (R1) avoids span mismatches.
5. **PyCG's library API reads files from disk.** Snapshots must be materialized with `git archive` into a temporary directory. That is safe (no checkout, no hooks or filters) and matches SDD §6.
6. **Risks with PyCG:**
   - one main author;
   - "Releases come later": no tagged 2.x release, so we pin a commit;
   - the pinned Rust 1.100.0 is newer than many distribution toolchains;
   - the 30 MB binary affects wheel size;
   - `Error::NotPorted` shows some features are still being ported.

## Not run

| Item | Reason |
|---|---|
| Data flow / slicing: PySpector, Joern, CodeQL | out of scope for steps 1–3; next R0 step |
| Pyrefly / SCIP indexers | P1 fallback; not needed while PyCG passes |
| PyCG macro-benchmark re-run | not attempted; upstream numbers quoted as claims |
| `cargo-deny` | not installed; licenses summarized from `cargo metadata` instead |
| Stable node ID ADR | planned R0 step 5 |

## Proposed next steps

1. Review and accept or amend [ADR 0001](../../docs/adr/0001-engine-selection.md).
2. Check PyCG as a library: call `pycg_analysis::analyse` from a throwaway Rust crate on the fixture, and confirm the callsite ranges map to Ruff `TextRange`s we can reuse for CFG and def-use.
3. Inspect PySpector and Joern for def-use reuse, as planned.
4. Draft the stable node ID ADR on top of PyCG's canonical names plus callsite spans.
