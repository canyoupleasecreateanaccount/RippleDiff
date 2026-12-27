# Verification plan

Trusted fixture `fixtures/checkout`: only `shop/pricing.py::calculate_discount` changes; direct callers `shop.orders.calculate_total` and `shop.audit.audit_discount`; transitive callers `shop.orders.create_order` and `shop.api.checkout`. `shop.other.calculate_discount` and its caller must be excluded. The audit ignores the return, so show call relation but no proven return-to-output flow; possible external effects must not be declared absent in general. External `get_fee()` in checkout is a stub boundary. Shipping branch depends on changed returned value.

Expected scenarios (fee=2; the product compares exactly, the oracle test asserts with an explicit `abs_tol=1e-9`, see SDD §9.3):

| price | discount | before discount/total/shipping/final | after |
|---|---|---|---|
| 100 | .30 | 30/70/10/82 | 20/80/0/82 |
| 100 | .40 | 40/60/10/72 | 20/80/0/82 |
| 100 | .10 | 10/90/0/92 | 10/90/0/92 |
| 100 | .25 | 25/75/10/87 | 20/80/0/82 |

First case is crucial: intermediate values and branch changed despite identical final output. The fixture is executable with a trusted oracle only; target projects must not be executed by static analysis.

The fixture is stored as `before/` and `after/` directories. Tests that need real Git history (merge-base, blob reading, renames) build a temporary repository from them at test time.

## Fixture backlog
- Alias and relative import, re-export, same-name methods in distinct classes, self/super, constructor and annotated receiver; inheritance and ambiguous dispatch explicitly possible/unresolved.
- Added/removed parameter and default, keyword-only, positional-only, omitted optional, invalid call; unsupported *args/**kwargs explicit.
- Reassignment, short circuit, nested if/else, multiple return, return value passed to another call, ignored return, shared global/mutation unknown; external stub omitted, unknown predicate, exception vs return.
- Added/deleted symbol, moved symbol ambiguous, renamed file, whitespace-only edit, syntax error, recursion/cycle, disconnected callers, >graph limit; no silent truncation.
- Malicious source text containing script terminators and HTML; path traversal, symlink, oversized files; no shell evaluation. Runtime deny filesystem/network/environment/host callbacks, bound loops/recursion/memory/time; no raw eval.
- Float/NaN/large integer representation and Python short-circuit vs JS; unsupported values not silently coerced.

## Metrics
Annotated edges: precision=TP/(TP+FP), recall=TP/(TP+FN), report unknown separately, avoid counting possible edges as proven. 100% exact expected edges for supported synthetic fixtures; not a claim for arbitrary repositories. Compare scenario values, execution status and branch IDs to trusted oracle. Capture source evidence per node and edge. Browser smoke across Chromium/Firefox on file://, offline, keyboard controls, code injection negative tests. Determinism on identical SHA inputs. Measure performance only on documented machine.

## Coverage

Line coverage of the Rust code is measured with
[cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov) over the whole
test suite (`cargo llvm-cov --release --summary-only`); the CI job summary
shows it. At v0.5: 77% of lines overall; at v0.7: 80.5%; at v0.8: 85.0%
over 48,600 lines. At v0.9: 85.3% of lines and 91% of functions over
52,100 lines: the value model (`value.rs`) 87%, exploration 90%, Decimal
90%, dates 95%, `pathlib` 93%, the evaluator (`eval.rs`) 81%, the
standard library models 82%, `match` 69%, `re` 71%, analysis, diff and
report modules above 90%, the CLI 91%. Two table-like modules stay
lowest: attributes of builtin values (`builtin_attrs.rs`, 50%) and
comparison of function values (`simulation/funcs.rs`, 68%), long tables
of cases that the tests reach only in part.

Semantics of the evaluator are checked case by case against CPython: the
`*_match_cpython` tests and `tests/batteries/*.py`. A battery is a Python
module whose `CASES = [(function, [args]), ...]` lists calls;
`batteries_match_cpython` runs every case through RippleDiff and CPython
(one process per module) and requires the same value (type and repr) or
exception type. At v0.9: 7,511 cases in 181 files, about 5,300 functions
and classes, from builtins, formatting and numbers to generators, `async`,
classes with metaclasses, `match`, Decimal and dates. To cover a new
construct, add cases that settle; cases the evaluator leaves UNKNOWN do
not belong in a battery.

Differential fuzzing complements the batteries: `scripts/fuzz/gen.py SEED
N` writes N random functions (ints, floats, strs, lists, dicts, tuples;
branches, loops, `try`, nested functions, comprehensions, f-strings, str
and container methods) with their `CASES`, and `scripts/fuzz/run.py
BINARY MODULE` runs them through RippleDiff and CPython and lists the
cases where a value or exception differs (UNKNOWN is allowed;
`extract.py` cuts one function out for a reproduction). The test suite
runs two seeds (`fuzzed_functions_match_cpython`); before a release, run
a few hundred seeds. The first 260 seeds (about 60,000 cases) found unbound
locals and undefined names read as unknown instead of raising, lists
changed while iterated, big-int slice bounds and Unicode whitespace; the
cases are kept in `tests/batteries/fuzz_regressions.py`.

The value flow has the same two. The cases of `tests/flows/*.txt` name the
functions whose return value a changed `predict(n)` must reach, in a report
that is complete (`changed_values_reach_the_functions_that_return_them`).
`scripts/fuzz/flows.py BINARY SEED COUNT [--reduce]` writes random programs
that hand dicts around (lists, attributes, module names, closures, lambdas,
`partial`, methods taken by name, and the ways of the standard library to
build, change and read containers) and write into them, runs each in CPython
with two versions of `predict`, and lists those where a function's result
differs and a complete report does not reach it. Run it for a few thousand
programs after a change of the flow; reduced programs go to `tests/flows/`.
