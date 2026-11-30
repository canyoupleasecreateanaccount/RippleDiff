# R1 report: simulation runtime

**Date:** 2026-11-30
**Scope:** R1 from the roadmap. Two simulator candidates compared head-to-head on the checkout fixture, on semantic probes against CPython, and as wasm in a browser opened from `file://` with the network blocked.
**Reproduce:** `research/r0/run_r0.sh <work-dir>` then `research/r1/run_r1.sh <work-dir>`. Raw outputs are in [`raw/`](raw/).

## Candidates

| Candidate | Revision | License | How it runs a slice |
|---|---|---|---|
| [Monty](https://github.com/pydantic/monty) (`monty` crate, in-process) | `1.7.0` (crates.io, 2026-11-24) | MIT | Python bytecode VM. No tracing hook, so the slice source is **instrumented**: each traced expression `E` becomes `t__("<key>", E)`, a host function that records the value and returns it. Calls are renamed to slice functions using PyCG resolution; boundary calls go to host stubs. See [`raw/instrumented-after.py`](raw/instrumented-after.py) |
| Bounded Ruff-AST evaluator (ours, [`sim-spike/src/eval.rs`](sim-spike/src/eval.rs)) | spike | Apache-2.0 | Walks the same Ruff `=0.0.22` AST used by PyCG and the static analysis, for the SDD §7.4 subset. Records a trace natively. Anything outside the subset returns `UNKNOWN` with a reason |

Both engines share the slice loader ([`slice.rs`](sim-spike/src/slice.rs)), which takes functions by canonical name and call targets from PyCG `pycg/1` JSON. They also share the trace format ([`trace.rs`](sim-spike/src/trace.rs)), keyed by (function, kind, line, column) of the same Ruff node, so their traces can be compared event by event.

## Environment

Same machine as R0 (4 vCPU Xeon @ 2.10 GHz, 15 GB RAM). Rust 1.100.0, Python 3.13.18 (oracle), Chromium 158.0.8127.36 via Playwright, wasm-bindgen 0.2.130.

## Results

### Checkout fixture: 4 scenarios × 2 versions × 2 engines

All 16 runs match the trusted oracle on discount amount, total, shipping and final output, **with Python types** (`float`, `float`, `int`, `float`). The evaluator and Monty produce **identical traces**: same events, order, values and types. Source: [`raw/fixture-report.json`](raw/fixture-report.json).

Paired comparison at 30% discount (evaluator trace, before → after), which is the SDD's key case:

| Node | Before | After | Comparison |
|---|---|---|---|
| `min(discount, 0.2)` (new in head) | — | 0.2 | NOT_COMPARABLE |
| `calculate_discount` return | 30.0 | 20.0 | DIFFERENT |
| `calculate_total` return | 70.0 | 80.0 | DIFFERENT |
| `create_order`: `total > 75` | False | True | DIFFERENT |
| `create_order`: `shipping` | 10 | 0 | DIFFERENT |
| `create_order` return | 80.0 | 80.0 | SAME |
| `get_fee()` stub | 2 | 2 | SAME |
| `checkout` return | 82.0 | 82.0 | SAME |

Equal final output with a different branch is visible, as SDD §4 requires.

### Semantics against CPython (26 probes)

[`probes/semantics.py`](probes/semantics.py) runs in CPython (with boundary functions replaced by the same stubs) and in both engines. Verdicts: MATCH (same status, type, `repr` and stub-call count), UNKNOWN (engine declined), WRONG. Source: [`raw/probes-report.json`](raw/probes-report.json).

| Probe | CPython | Evaluator | Monty |
|---|---|---|---|
| `a and side()` / `a or side()`, with stub-call counts | 0, 5, 5, 3 | MATCH ×4 | MATCH ×4 |
| `a or b` returns the operand | 2.5 | MATCH | MATCH |
| chained `1 < x < 3` | True / False | MATCH | MATCH |
| `7 / 2`, `(-7 // 2) * 10 + -7 % 2` | 3.5, -39 | MATCH | MATCH |
| `1 / 0` | ZeroDivisionError | MATCH | MATCH |
| `True + 1`, `0.1 + 0.2` | 2, 0.30000000000000004 | MATCH | MATCH |
| `10**10 * 10**10` | 100000000000000000000 | UNKNOWN (i64 overflow) | UNKNOWN (our conversion refuses ints beyond i64) |
| unbounded recursion | RecursionError | MATCH | MATCH |
| `while` loop summing 4..1 | 10 | UNKNOWN (loops outside subset) | MATCH |
| `while True: a = a + 1` | (timeout) | UNKNOWN | UNKNOWN (suspension budget: every iteration calls the tracer) |
| `while True: pass` | (timeout) | UNKNOWN | ERROR TimeoutError after 508 ms (Monty's own turn limit) |
| literal default `b=3` | 6 | MATCH | MATCH |
| `None < 1` | TypeError | MATCH | MATCH |
| `min(1, 1.0)` keeps first on tie | 1 (int) | MATCH | MATCH |
| conditional expression | 3 | MATCH | MATCH |
| `1 if a else undefined_name` | 1 / NameError | MATCH / UNKNOWN | MATCH / MATCH |
| string return | 'x' | UNKNOWN | UNKNOWN (our conversion) |
| `if/elif/else` with stub | 0.0, 2.5 | MATCH | MATCH |

**WRONG: 0 for both engines.** Monty covers more of Python: loops, `NameError` at run time, strings once conversion supports them. The evaluator declines everything outside the subset, which is the intended behavior for V1.

### Browser, offline, `file://`

[`browser/build_page.py`](browser/build_page.py) builds one HTML file with both wasm modules (base64), the fixture sources and PyCG call data embedded. [`browser/check.mjs`](browser/check.mjs) opens it from `file://` in Chromium with every non-`file:`/`blob:`/`data:` request aborted. Each engine runs in a Web Worker created from a Blob URL. Source: [`raw/browser-report.json`](raw/browser-report.json).

| | Evaluator | Monty |
|---|---|---|
| Builds for `wasm32-unknown-unknown` | yes, no imports | yes, needs `wasm-bindgen` glue (7.8 KB JS) for `getRandomValues` (via `ahash`/`getrandom`) and `performance.now` (via `web-time`) |
| Wasm size (raw / gzip) | 1.33 MB / 0.61 MB | 6.22 MB after wasm-bindgen (6.91 MB before) / 2.48 MB |
| Size inside a single HTML (base64) | 1.8 MB | 8.3 MB |
| Instantiate in worker | 3.4 ms | 24.3 ms |
| First scenario / median scenario | 7.9 ms / 0.6 ms | 47.5 ms / 2.9 ms |
| Results vs oracle, engines agree | 16/16, identical traces | 16/16, identical traces |
| Network requests | 0 | 0 |
| `while True: pass` | UNKNOWN in 15 ms | own 500 ms turn limit works in wasm: `TimeoutError` after ~522 ms (3 of 3 runs). With the limit off, `worker.terminate()` stopped it |

### Native speed (release build, per scenario run)

| | Evaluator | Monty |
|---|---|---|
| Median | 14 µs | 306 µs |
| Max (first run, cold) | 120 µs | 4.7 ms |

Both are far below the N04 target (≤ 200 ms p95 per update).

## Findings

1. **Both candidates are correct on everything we tested.** Neither produced a wrong value. Monty passes the gate it was given in SDD §9.2 and §13: oracle agreement, offline wasm from `file://`, denied capabilities (OS calls aborted, unknown host names undefined), working resource limits.
2. **Monty needs source instrumentation; the evaluator does not.** Monty's trace comes from rewriting the slice source with nested `t__(...)` wrappers. That is a second code generator whose equivalence to the original we must argue and test (SDD §9.2: "if instrumentation is required, demonstrate equivalence"). It also costs one host suspension per traced value, so a loop with a traced assignment hits the suspension budget rather than a time limit. The evaluator's trace is a by-product of evaluation on the same AST nodes the static graph uses.
3. **Two parsers with Monty.** Monty `1.7.0` pins Ruff `0.0.21`, while PyCG and our analysis use `0.0.22`. Linking both works (Cargo keeps both copies) but adds size. Instrumentation is computed on one AST and executed after re-parsing by another, so the two Ruff versions must stay in step.
4. **Size and speed favor the evaluator.** It makes the single-file report about 6.5 MB smaller in base64, instantiates about 7× faster, and runs scenarios about 5× faster in the browser and about 20× faster natively. None of these is a blocker for Monty.
5. **The evaluator's main cost is ownership of semantics.** Every construct it supports must match CPython. The probe runner (CPython vs engine, MATCH/UNKNOWN/WRONG) is the mechanism: a construct enters the subset only with differential probes. Integer overflow beyond i64, float `//`/`%`, loops, containers and strings are currently UNKNOWN by design.
6. **Monty's extra coverage matters beyond V1.** Loops, containers, strings and exceptions are deferred in SDD §7.4 for V1. If the subset grows a lot, Monty becomes the cheaper way to get them.
7. **Adapter notes for either engine:**
   - Monty reports its time limit as a Python `TimeoutError`. The adapter must map it to `UNKNOWN (budget)`, not `ERROR`.
   - The worker timeout used as a backstop must not include wasm decode and instantiate time.

## Not run

| Item | Reason |
|---|---|
| Monty's official browser path (`monty-wasm-runtime` for `wasm32-wasip1` + jco + preview2-shim) | Not needed: the in-process crate already ran in the browser. Measure it if Monty is chosen later |
| `monty-pool` subprocess isolation for native runs | V1 runs simulation in the report (browser worker). The native CLI does not execute scenarios by default |
| Memory limits (`max_memory` needs `monty-alloc` armed in the executable) | Not configured in the spike |
| Firefox | Playwright Firefox not installed here; needed for SDD §16 browser matrix |

## Outcome

[ADR 0002](../../docs/adr/0002-simulation-runtime.md) proposes the bounded Ruff-AST evaluator for V1, with Monty as the documented path when the supported subset grows.
