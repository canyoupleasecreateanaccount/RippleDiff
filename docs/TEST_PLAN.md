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

## What shows each acceptance criterion

The criteria are those of the design document ([SDD.md](SDD.md), "Acceptance criteria"). `tests/acceptance.rs` checks that what is named here exists.

| Criterion | Shown by |
|---|---|
| A01 | `tests/cli.rs`: `a01_checkout_callers_are_exact` |
| A02 | `tests/acceptance.rs`: `a02_names_methods_and_arguments_are_resolved` |
| A03 | `tests/cli.rs`: `a03_changed_return_reaches_total_shipping_branch_and_final_return` |
| A04 | `tests/cli.rs`: `a04_union_shows_added_and_removed_calls_and_conditions` |
| A05 | `tests/cli.rs`: `a05_checkout_scenarios_match_the_oracle` |
| A06 | `tests/cli.rs`: `a06_new_parameters_use_defaults_or_stay_unknown`, `a06_missing_stub_keeps_independent_values`, `a06_unknown_predicate_blocks_only_dependent_code`, `a06_short_circuit_and_exceptions`, `a06_entry_missing_in_one_version_and_invalid_scenarios` |
| A07 | `tests/acceptance.rs`: `a07_cycles_and_limits_end_with_a_partial_report`; nesting and time in `tests/hardening.rs`: `deeply_nested_source_is_skipped_as_unparsed`, and `tests/limits.rs`: `the_static_search_does_not_grow_without_end` |
| A08 | `tests/acceptance.rs`: `a08_the_graph_has_evidence_and_does_not_change`; `tests/cli.rs`: `output_is_deterministic_and_matches_schema` |
| A09 | `tests/report.rs`: `report_html_end_to_end_in_a_browser`, which runs `tests/e2e/report.e2e.mjs` (`chromium`, `firefox`) from local files with the network blocked; CI installs both browsers |
| A10 | `tests/report.rs`: `report_html_is_self_contained_and_escaped`; `tests/limits.rs`: `sizes_are_checked_before_allocating`, `explore_is_bounded`, `the_trace_is_bounded` |
| A11 | `tests/acceptance.rs`: `a11_the_example_workflow_only_reads`; `tests/cli.rs`: `summary_markdown_strict_and_artifact_url` |
| A12 | `.github/workflows/release.yml`: `smoke` installs each wheel on its platform without an index and starts it; `scripts/smoke.sh`: `analyze` on macOS and Windows in CI |
| A13 | `.github/workflows/audit.yml`: `cargo-deny` checks licenses and advisories; `docs/THIRD_PARTY_REPORT.md`: `license`; `docs/PILOT.md`: `UNKNOWN`; `SECURITY.md`: `report` |

## Metrics
Annotated edges: precision=TP/(TP+FP), recall=TP/(TP+FN), report unknown separately, avoid counting possible edges as proven. 100% exact expected edges for supported synthetic fixtures; not a claim for arbitrary repositories. Compare scenario values, execution status and branch IDs to trusted oracle. Capture source evidence per node and edge. Browser smoke across Chromium/Firefox on file://, offline, keyboard controls, code injection negative tests. Determinism on identical SHA inputs. Measure performance only on documented machine.

## Coverage

Line coverage of the Rust code is measured with
[cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov) over the whole
test suite (`cargo llvm-cov --release --summary-only`); the CI job summary
shows it. At v0.5: 77% of lines overall; at v0.7: 80.5%; at v0.8: 85.0%
over 48,600 lines. At v0.9: 88.3% of lines and 91% of functions over
101,700 lines: the value model (`value.rs`) 90%, exploration 91%, Decimal
90%, dates 96%, `pathlib` 93%, the evaluator (`eval.rs`) 84%, the
standard library models 84%, attributes of builtin values 96%, comparison
of function values (`simulation/funcs.rs`) 84%, the CLI 92%. Lowest are
`match` (60%), the search for the objects behind a name
(`alias/found.rs`, 64%), and `re` (64% and 72%).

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
