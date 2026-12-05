# Backlog

Ideas and known gaps after v0.6, roughly by priority. Each item says why
it matters; nothing here is promised. Pilots that found an item are in
[PILOT.md](PILOT.md).

## Robustness and security

Found by the audit after 0.6.0; what it fixed is in the changelog.

- No wall-clock limit in the command line: a file with 30,000 `elif`
  branches or 20,000 chained functions keeps one run busy for minutes (the
  browser stops a run after 3 s, Explore after 20 s). Add `--timeout` with
  a partial report.
- Code that is slow without being large: some dict shapes take time
  quadratic in their size within the step limit. Count such work as
  steps.
- A chain of about 330,000 nested values (`a = [a]` in a loop) overflows
  the stack when the evaluator frees it on an 8 MB stack; the command line
  runs on a 512 MB thread, the browser simulator restarts its worker after
  the trap. Free such values in a loop.
- The 200-level limit on source nesting also skips a valid file with one
  expression of more than 200 chained operators (generated tables); count
  operator chains by what the parser really needs.
- An int beyond 64 bits where the evaluator needs a machine int (an index,
  a `range` argument, `date(2**63, 1, 1)`) is unknown or raises a
  `TypeError` with a wording CPython does not use; `-Counter()` is not
  modeled.
- The hash-based Content-Security-Policy is checked in Chromium only, and
  the paths of the output-directory checks are not tested on Windows
  beyond the end-to-end run.
- Bidirectional and invisible Unicode characters in source and values are
  shown as they are; mark them, as code review tools do.
- The macOS arm64 wheel is cross-compiled and checked, not run (GitHub's
  arm64 runners are often unavailable); the others run `--version` in the
  release workflow, and CI analyzes a small repository on macOS and
  Windows.
- The coverage badge in the README is static; publish the figure from CI
  to a badge endpoint. CI fails below 75% line coverage.
- `src/languages/python/eval.rs` (about 12,000 lines) and `tests/cli.rs`
  (about 6,000) are hard to review; split them by topic.

## Report and UI

- Redesign of the report UI.
- Scenario editor: fields start empty with a red "number expected"; prefill
  them from defaults, annotations or the first Explore case, and pick the
  field type from the annotation (not always `float`).
- Stub list in the editor: show only calls the chosen entry really reaches,
  and say which are optional.
- Explore table: a "real call" option is shown for stubs of calls whose
  result was unknown; explain stub values as assumptions next to each case.
- Report size: tens of MB for helpers with hundreds of callers; compress
  embedded data or load parts on demand.
- Summary page for the whole pull request: what changed, what Explore found,
  what stayed unknown and why.

## Simulation (each item turns UNKNOWN into values)

Unknown cases are 43.6% on the regression suite (153 repositories, 446
pull requests; it was 63.7% at the start), 44.1% on the 110 libraries of
the fifth pilot and 48.0% on the 1,000 repositories of the sixth; the
goal is 30%. The sixth pilot ranks the first reason a run became unknown
(explored cases, repositories):

- Boundary calls without a stub (64k, 352) and names that are neither
  locals nor module constants (63k, 409; mostly `import torch` inside a
  function): since the external values of the release after 0.6.0 these
  no longer stop a run. What is left is every use that needs the real
  value. Next steps: compare the sequence of outside calls between the
  versions (an "effects changed" result), and the same treatment for
  objects of classes the simulation cannot build.
- Decorators `@X(args)` from outside the analyzed code (39k, 142).
  Running the function as if undecorated would be wrong for decorators
  that change behavior (`lru_cache` is harmless, `retry` or `validator`
  is not): this needs a decision on which decorators count as
  transparent.
  Decorators of the analyzed code that give back the function they are
  given no longer stop a run; a method that does (`@app.command()` on a
  module-level object) and a decorator with a branch that returns
  something else still do.
- Methods that need an object Explore cannot build (29k, 201).
  `super().__init__` into a base class outside the analyzed code (20k,
  108) no longer stops a run since the release after 0.6.0.
- Unresolved (26k, 260) and several possible (15k, 109) call targets.
- Unknown comparisons (17k, 203) and module-level values that may change
  at import time (15k, 128).
- A callee that stops early and may change a mutable object it received:
  the mutation analysis is conservative about objects passed to calls it
  cannot resolve.
- Iterating a set where order matters: CPython's hash order (and string
  hash randomization) would have to be modeled; order-independent set
  operations are simulated.

- Generator `send()`/`throw()`; `@contextmanager` in a `with` of several
  items or through `ExitStack` (a one-item `with`, an Explore entry and
  lazily run stateful generators are simulated).
- Methods built by factories at class level (`visit_Add = binop("+")` in
  jinja).
- Module-level caches filled at import by code that is not a constructor
  call with constant arguments.
- Exception objects for the remaining errors the evaluator raises itself
  (those whose wording is not yet checked against CPython), and attributes
  set by custom exception constructors beyond `args`.
- Aware datetimes and `tzinfo` subclasses (dateutil).
- `getattr` on str and other builtin values, `hasattr` beyond objects.
- More of the standard library: `ChainMap`, `fractions.Fraction`,
  `urllib.parse`, `pathlib.Path`, `array`; `sort_keys` with keys of mixed
  kinds (CPython's error text depends on its sort's comparison order).
- `asyncio` beyond `sleep` and the primitives of one task (`gather`,
  tasks), `async for`, `@asynccontextmanager`.
- Subclasses of builtin types (`class S(str)`), `__mro__`, classes defined
  inside functions, `setattr` on classes, `__getattr__`.
- Descriptors: `__delete__`, `property(fget)` assigned in a class body
  (read as an outside value), `obj.__dict__` beyond lookups by name,
  and a class attribute whose call gives an unknown value (an assignment
  to it is stored as if it were no descriptor).
- Explore builds a str for parameters used as `pathlib.Path` or as a
  dict through an attribute (`self.cfg.get(...)` on a stub result):
  `str.get()/exists()/resolve() with these arguments` in the sixth pilot.
- `id()`, `dir()`, `vars()`, `open()` and `input()` stay unknown (the
  sixth pilot: about 5,000 cases).

## Explore

- Parameters typed with classes whose constructors take other complex
  objects (click's and flask's `Context`, httpx's `Client`): build them
  recursively. Explore can already generate bounded field-based inputs for
  some plain method receivers with unchanged initialization.
- Functions added or removed by the change: show sample outputs of the one
  version instead of skipping them.
- Add a per-run time budget in the browser. Large grids now sample pairs
  within the existing case budget.
- PyCG's call graph dominates the time on large repositories (3 of 446
  runs of the regression suite and 49 of 1,852 runs of the sixth pilot hit
  the time limit): cache it per commit or build it only for the modules a
  change reaches.
- Extend caller replay to receiver fields, local aliases, more argument
  expressions, and recursive call groups.
- Mined inputs: also mine instance-method calls whose receiver class is
  known (`Thing(...).method(1)`), fixture return values, and non-literal
  arguments built from constructors with literal arguments.

## Analysis

- Ambiguous call targets: pick by the receiver's runtime class when it is
  known.
- Other languages through adapters (the SDD's long-term goal).

## Quality

- Raise line coverage of the evaluator and exploration with more CPython
  differential cases: add modules to `tests/batteries/` (each lists
  `CASES`; the test compares every case with CPython).
- The pilots run as a regression suite by hand (`scripts/pilot/`,
  docs/PILOT.md); run a small fixed part of it in CI.
- Resource-limit tests feed the analyzer hostile files by hand-written
  shapes; fuzz the parser and evaluator entry points (`cargo fuzz`).
