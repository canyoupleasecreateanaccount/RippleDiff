# ADR 0002: Simulation runtime

**Status:** ACCEPTED (approved by the maintainer, 2026-11-30)
**Date:** 2026-11-30
**Evidence:** [research/r1/REPORT.md](../../research/r1/REPORT.md), raw outputs in `research/r1/raw/`, reproducible with `research/r1/run_r1.sh`

## Context

SDD §9 requires paired, user-controlled evaluation of a bounded slice in both revisions. It must show intermediate values and branches, run offline in a single HTML report (SDD §9.4), deny host capabilities, enforce resource limits, and never execute target code with a host Python. SDD §9.2 and §13, as amended, made Monty and a bounded evaluator over the Ruff AST equal R1 candidates.

## Alternatives considered

| Option | R1 result |
|---|---|
| Monty 1.7.0, in-process `monty` crate, with source instrumentation | Correct on all fixture scenarios and probes (0 wrong). Runs offline in a browser worker from `file://`; its turn time limit works in wasm. Needs a source rewriter to get traces (one host suspension per traced value), a second Ruff version (0.0.21), 6.2 MB wasm plus wasm-bindgen glue |
| Bounded Ruff-AST evaluator (ours) | Correct on all fixture scenarios and probes (0 wrong); declines constructs outside the subset as UNKNOWN. Native trace on the shared AST, 1.3 MB wasm with no imports, about 5× faster in the browser |
| RustPython or another runtime | Not evaluated; both P0 candidates passed |
| Raw JavaScript transpilation, host Python | Excluded by SDD §9.2 |

## Decision

1. **V1 simulator: the bounded Ruff-AST evaluator**, compiled to wasm for the report and natively for tests. It covers exactly the SDD §7.4 simulation subset and returns `UNKNOWN` with a reason for anything else.
2. **Semantics are owned through differential testing.** A construct enters the subset only together with probes that compare it against CPython on trusted synthetic code (MATCH/UNKNOWN/WRONG, with WRONG failing CI). The R1 probe runner is the seed of that suite.
3. **Monty is the documented extension path.** If the subset must grow beyond what is cheap to own (loops with containers, strings, exceptions, classes), revisit this ADR with Monty. Its R1 spike (instrumentation, host stubs, limits, wasm build) stays in `research/r1/` as a working starting point.
4. **Isolation and limits:**
   - In the report, the evaluator runs in a dedicated Web Worker with no imports and a step and depth budget.
   - The page also keeps a worker-terminate backstop, timed from after instantiation.
   - Results carry the scenario revision so stale results are never shown (SDD §9.2).

## Consequences

- One parser version and one AST for static analysis and simulation; trace nodes are the graph's nodes (ADR 0003 IDs), with no instrumentation equivalence to prove.
- Smaller report: about 0.6 MB gzip for the engine, instead of 2.5 MB.
- We maintain Python semantics for the subset (int/float/bool/None arithmetic and comparisons, short-circuit, chained comparisons, calls with positional, keyword and literal-default binding, `min`/`max`/`abs`). Ints beyond i64 are UNKNOWN until arbitrary precision is added.
- Loops are UNKNOWN in V1, as SDD §7.4 already allows; Monty already handles them, which is the trigger for revisiting.

## Rollback / fallback

Switch the adapter to Monty using the R1 spike:
- source instrumentation, host stubs, denied OS calls;
- `TimeoutError` mapped to `UNKNOWN (budget)`;
- pin Monty and align its Ruff version with ADR 0001's pin.

## Review

- [x] Maintainer approval (2026-11-30)
