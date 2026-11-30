# Reuse audit (desk research, 2026-11-29)

All candidates below are untested in this environment. License entries are upstream claims where documented, not legal clearance; pin exact SHA/version and inspect transitive licenses before copying or distribution. Prefer integration through stable API or JSON before maintaining a fork.

| Need | Candidate / upstream | What to validate | Decision |
|---|---|---|---|
| Python parser | [Ruff](https://github.com/astral-sh/ruff) MIT | ranges, signatures, Python versions; internal APIs, compatible revision | Prefer with pycg/pycfg; don't maintain parser |
| Call graph | [PyCG 2.0](https://github.com/vitsalis/PyCG) Apache-2.0 (Rust engine, restarted 2026); [pycg-rs](https://github.com/nwyin/pycg-rs) MIT | callsite edges, aliases, self, inheritance, return-type propagation, unresolved diagnostics; library vs CLI | R0 done: PyCG 2.0 selected (ADR 0001, accepted); pycg-rs rejected for silently invented edges. See `research/r0/REPORT.md` |
| CFG | [pycfg-rs](https://github.com/nwyin/pycfg-rs) MIT | branch labels, source ranges, short circuit, join points, common parser revision | R0 done: correct on simple branches, but no AST link, no short-circuit split, conflicting Ruff pin; reference only, own CFG on PyCG's Ruff version |
| References/types | [Pyrefly](https://github.com/facebook/pyrefly), [SCIP indexers](https://sourcegraph.com/docs/code-navigation/precise-code-navigation) | method resolution precision without installed target dependencies; index format/license | P1 optional fallback, no LSP server required in V1 |
| Alternative graph | [pyscope](https://docs.rs/crate/pyscope/latest), [repomap](https://github.com/SylphxAI/repomap), PyCG 2021 Python engine (superseded by PyCG 2.0) | evidence, APIs, false-positive rates and licensing | P1 alternative to pycg-rs |
| Data flow | [PySpector](https://github.com/ParzivalHack/PySpector) | reusable def-use vs security-only taint, interproc returns and field sensitivity | R0 done: security taint only, AST from CPython via JSON; rejected as dependency, design reference. `ruff_python_semantic` CFG is a stub. Own def-use on Ruff AST (`research/r0/REPORT.md`) |
| Slicing | [Joern](https://docs.joern.io/cpg-slicing/), [CodeQL Python](https://codeql.github.com/docs/codeql-language-guides/analyzing-data-flow-in-python/), [Microsoft python-program-analysis](https://github.com/microsoft/python-program-analysis) (archived) | forward and backward slice; output mapping; license/redistribution; Joern runtime overhead; Microsoft intra-proc vs interproc | Reference / benchmark; not bundled by default |
| Structural diff | [Difftastic](https://github.com/Wilfred/difftastic), [GumTree](https://github.com/GumTreeDiff/gumtree) | stable matching/rename and JSON API, license | Reference; simple qualified-symbol matching first |
| Sandbox | [Monty](https://github.com/pydantic/monty) MIT OSS; [security](https://github.com/pydantic/monty/blob/main/docs/security.md) | selected local functions, stubs, intermediate traces, short-circuit, resource caps, WASM file:// offline; host callbacks denied | R1 done: correct, offline wasm works, needs source instrumentation and Ruff 0.0.21; extension path in ADR 0002 (proposed) |
| Simulator (equal candidate) | Bounded subset evaluator over the Ruff AST, owned by this project | supported subset (arithmetic, comparisons, if/elif/else, short-circuit, return, local calls) matches CPython; native trace; resource caps; WASM size | R1 done: correct, native trace, 1.3 MB wasm; proposed V1 simulator (ADR 0002) |
| Sandbox fallback | [RustPython](https://github.com/RustPython/RustPython), [interpretthis](https://docs.rs/crate/interpretthis/latest) | support, WASM, security and isolation, licensing | P1 only if both P0 simulator candidates fail |
| Behavior difference | [CrossHair](https://crosshair.readthedocs.io/en/latest/diff_behavior.html), [ChangeGuard](https://github.com/sola-st/ChangeGuard) | comparison algorithms, corpus, runtime requirements | Reference/oracle on trusted fixtures only; no LLM required by V1 |
| Visual graph | [React Flow layout](https://reactflow.dev/learn/layouting/layouting), Dagre/ELK | graph diff styling, zoom, collapsible nodes, offline asset embedding | Reuse; Dagre first, ELK if needed |
| Packaging | [Maturin binary bindings](https://www.maturin.rs/bindings) | cross-platform wheels, native/WASM assets | Reuse |
| CI | [GitHub security guidance](https://docs.github.com/en/actions/reference/security/secure-use) | read-only checkout, artifact upload, fork behavior, separate privileged publisher if needed | Reuse existing CI, no new service |

## Closest products to try
- [codebase-map](https://pypi.org/project/codebase-map/) — dual-snapshot graph, impact and offline report; baseline for report design.
- [Semantic Vision](https://github.com/venom21adi/Semantic_Vision) — local call/impact/lineage visualizations; inspect usability.
- [mapdiff](https://pypi.org/project/mapdiff/) and [codiff](https://pypi.org/project/codiff/) — structural PR graph comparison; check output formats and reuse rights.
- [repomap](https://github.com/SylphxAI/repomap) — multilingual code navigation/impact; assess whether its graph is precise enough for Python.
- [Python Tutor](https://pythontutor.com/python-compiler.html) — execution visualization UX reference, not an offline PR analyzer.

No audited documentation demonstrated the complete combination of transitive impact, value/control lineage, paired scenario simulation, offline interactive report and PR artifacts. This is a bounded search, not proof of uniqueness.

## What we likely still own
Integration adapter and canonical IDs; before/after graph matching and evidence; selection of affected slice and mapping of external inputs; instrumentation to produce comparable intermediate values; scenario mapping and UNKNOWN propagation; unified reviewer UX and report bundling. Re-check existing graph tools for each before writing. Do not create a general-purpose interpreter; the bounded subset evaluator competes with Monty in R1; do not write a general-purpose graph database or parser.

## Spike protocol
For each candidate record URL, exact SHA/tag, license/NOTICE, install command, output fixture, edge precision/recall on annotated cases, unresolved behavior, wall time and RSS, API integration effort, binary size, offline operation, failure mode. Capture raw output and logs with secrets removed. Mark NOT RUN if unavailable; no estimates represented as measurements. Compare pycg-rs with one independent baseline and pycfg-rs on fixture branches; then compare Monty and the bounded subset evaluator, native and browser, against the trusted CPython oracle. Decide in ADR, not by star count.
