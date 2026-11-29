# R0 report: static analysis candidates

**Date:** 2026-11-29
**Scope:** R0 in full: fixture as Git history, parser compatibility, call-graph and CFG candidates against annotated ground truth, PyCG as a library, data-flow candidates, stable node IDs.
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

## PyCG as a library

Spike: [`pycg-lib-spike/`](pycg-lib-spike/) (disposable). It calls `pycg_analysis::analyse` from a separate crate (git dependency at `b9c8fdfc`), parses the same files with Ruff `=0.0.22`, and checks that every PyCG callsite span equals exactly one AST node range.

| Input | Resolved sites | Unresolved sites | Span mismatches |
|---|---|---|---|
| checkout fixture | 8 (all `ExprCall`) | 0 | 0 |
| probes, including Cyrillic and emoji before a call, two equal calls on one line, implicit `for`/`with`/`+`, decorator | 19 (14 calls, 5 implicit or decorator) | 3 | 0 |
| `pip/_internal` | 7,931 (6,763 calls, 1,168 implicit or decorator) | 205: 110 `outside value`, 94 `no value`, 1 `computed name` | 0 |

Outputs: [`raw/lib-spike-checkout.txt`](raw/lib-spike-checkout.txt), [`raw/lib-spike-probes.txt`](raw/lib-spike-probes.txt), [`raw/lib-spike-pip-summary.txt`](raw/lib-spike-pip-summary.txt).

What this shows:

- **Columns are 0-based UTF-8 byte offsets**, matching Python `ast`.
- **Implicit calls do not always anchor on an expression.** They can anchor on statements (`x &= y`) and f-string interpolation elements (`f"{req}"` calls `__str__`). The first version of the spike only collected expressions and reported 59 mismatches on pip, all of this kind; collecting those node types brought it to 0.
- **The library API works** as a git dependency from a separate crate. It catches internal panics and returns `Error::NotPorted` for unported features.
- **Output is deterministic** (byte-identical across runs).
- **Repeated definitions are merged.** Three definitions of one name in one scope become one node with the first span. ADR 0003 handles this in our adapter.

## Data flow candidates

| Candidate | Finding | Decision |
|---|---|---|
| [PySpector](https://github.com/ParzivalHack/PySpector) `3b4fb235` (Apache-2.0) | Security taint engine: state is `variable → set of taint origins`, with sources, sinks and sanitizers. The AST comes from CPython's `ast` module, serialized to JSON for the Rust core, so it needs a Python runtime. Its Rust core also depends on `reqwest` for supply-chain checks | Reject as a dependency; its worklist and function-summary design is a reference |
| `ruff_python_semantic` `=0.0.22` (MIT, crates.io) | Has a `cfg` module linked to `&[Stmt]`, but the builder only handles `return` and `raise`: `if`, `while`, `for`, `try`, `with` and `match` are empty arms and the only edge condition is `Always`. Its `SemanticModel` (bindings, references) is filled by `ruff_linter`'s checker, not by the crate itself | Not usable for CFG; `SemanticModel` noted as a possible later aid for name binding |
| Joern | JVM, out-of-process, cannot ship in a single CLI binary | NOT RUN; reference only, as planned in SDD §13 |
| Microsoft python-program-analysis | Archived, TypeScript | NOT RUN; reference only |

**Conclusion:** no reusable engine covers def-use and control dependence for the SDD §7.4 subset on our AST. We implement it on the Ruff AST: CFG with short-circuit split, reaching definitions, argument-to-parameter binding, return-to-callsite, and control dependence. pycfg-rs and PySpector are references. The size is bounded by the §7.4 subset.

## Not run

| Item | Reason |
|---|---|
| Joern, Microsoft python-program-analysis | JVM / archived TypeScript; reference only |
| Pyrefly / SCIP indexers | P1 fallback; not needed while PyCG passes |
| PyCG macro-benchmark re-run | not attempted; upstream numbers quoted as claims |
| `cargo-deny` | not installed; licenses summarized from `cargo metadata` instead |

## Outcome

- [ADR 0001](../../docs/adr/0001-engine-selection.md): PyCG 2.0 + Ruff `=0.0.22`; own CFG and def-use. **Accepted.**
- [ADR 0003](../../docs/adr/0003-stable-node-ids.md): stable node IDs and coordinates. **Proposed.**
- R0 is complete once ADR 0003 is reviewed. Next is R1 (simulator: Monty vs bounded Ruff-AST evaluator, ADR 0002).
