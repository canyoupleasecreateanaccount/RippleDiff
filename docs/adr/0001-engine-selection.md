# ADR 0001: Static analysis engine selection

**Status:** ACCEPTED (approved by the maintainer, 2026-11-29)
**Date:** 2026-11-29
**Evidence:** [research/r0/REPORT.md](../../research/r0/REPORT.md), raw outputs in `research/r0/raw/`, reproducible with `research/r0/run_r0.sh`

## Context

SDD §7 needs a Python call graph with callsite evidence, explicit unresolved targets, and a control-flow and def-use layer for the supported subset (§7.4). SDD §13 named pycg-rs (call graph) and pycfg-rs (CFG) as first candidates, with the Ruff parser underneath. The roadmap's go/no-go rule rejects any engine that silently invents targets or drops unresolved dependencies.

## Alternatives considered

| Option | Result in R0 |
|---|---|
| pycg-rs `450609d9` (MIT) | Rejected. Invents edges through return-value propagation with no diagnostic; misses override and callback targets; no callsite locations; Ruff git dependency |
| pycfg-rs `6eb76a89` (MIT) | Not integrated. Correct on simple branches, but no AST link in its API, no short-circuit decomposition, conflicting Ruff pin. Used as a design reference |
| PyCG 2.0 `b9c8fdfc` (Apache-2.0) | Selected for the call graph. Exact on fixture and probes, unresolved sites with causes, callsite spans, crates.io Ruff dependency |
| Write our own resolver | Not needed while PyCG passes |

## Decision

1. **Call graph: integrate PyCG 2.0** as a pinned Cargo git dependency on `pycg-analysis` at an exact commit. Wrap it behind the language adapter interface (SDD §5.1), mapping its canonical names and callsite spans into the canonical graph (SDD §8). If the library API proves unsuitable, fall back to running the `pycg` binary and reading its `pycg/1` JSON.
2. **Parser: Ruff `ruff_python_*` at the version PyCG pins** (`=0.0.22` from crates.io). All project-owned analysis (CFG, def-use, R1 subset evaluator) parses with the same version, so spans agree.
3. **CFG and def-use: implement the SDD §7.4 subset ourselves** on the Ruff AST. Use pycfg-rs as a reference (MIT, attribution if any code is adapted). Continue the planned data-flow reuse check (PySpector, Joern) before writing def-use.
4. **Snapshots:** materialize each commit with `git archive` into a temporary directory for PyCG, since its API reads files from disk. No checkout, hooks or filters.

## Consequences

- RippleDiff's MSRV follows PyCG's pinned toolchain (currently Rust 1.100.0).
- Wheel size grows by about 30 MB (typeshed-derived stub data inside PyCG). This needs measurement against packaging goals.
- NOTICE must carry attribution for PyCG (Apache-2.0) and typeshed stub data (Apache-2.0).
- Ruff crates on crates.io keep `cargo install` and crates.io publication possible.
- We depend on a project with one main author and no tagged 2.x release, so we pin commits and track upstream.

## Rollback / fallback

If PyCG regresses or stalls: keep the adapter boundary. Run the pinned binary as a subprocess, or fork the crates under Apache-2.0 with notices. Pyrefly/SCIP remain P1 alternatives for method resolution.

## Review

- [x] Maintainer approval (2026-11-29)
