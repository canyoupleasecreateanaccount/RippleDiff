# Backlog

Ideas and known gaps for after v0.5, roughly by priority. Each item says
why it matters; nothing here is promised. Pilots that found an item are in
[PILOT.md](PILOT.md).

## Release

- Smoke-test wheels on macOS and Windows (built by the release workflow,
  tested so far on Linux x86_64 only).
- Keep the coverage badge in the README current (it is static), or publish
  coverage from CI to a badge endpoint.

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

The fourth pilot (153 repositories, 446 pull requests), rerun after the
module-state, mutation-analysis, set, closure, generator and async work
(unknown cases 63.7% -> 53.5%), ranks the first reason a run became
unknown; the top ones, by explored cases:

- Module-level names that are not constants (93k cases, 119 repositories):
  mostly imported stdlib modules used for environment state (`os`, `sys`,
  `re`) and module objects built by code that is not a constructor call
  with constant arguments. Next: stub dimensions for `sys.platform`,
  `os.name`, `os.environ` in Explore.
- A callee that stops early and may change a mutable object it received
  (82k, 98): the mutation analysis is conservative about objects passed to
  calls it cannot resolve. Only the code after the stop is checked now.
- Generators that may change state (28k, 56): the same analysis decides;
  finer tracking of what a generator changes would let more of them run.
- Methods that need an object receiver (25k, 80) and boundary calls
  without stubs (26k, 84).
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
- `await`, `yield` and decorators with arguments defined outside the
  analyzed code (each 6-8k cases in the fourth pilot).
- Aware datetimes and `tzinfo` subclasses (dateutil).
- `getattr` on str and other builtin values, `hasattr` beyond objects.
- More of the standard library: `ChainMap`, `fractions.Fraction`,
  `urllib.parse`, `pathlib.Path`, `array`; `sort_keys` with keys of mixed
  kinds (CPython's error text depends on its sort's comparison order).
  (`re`, the pure parts of `os.path`, `namedtuple()`, `map()` over several
  iterables, `io.StringIO`/`BytesIO` and `inspect.signature` are done.)
- `asyncio` beyond `sleep` and the primitives of one task (`gather`,
  tasks), `async for`, `@asynccontextmanager`.
- Subclasses of builtin types (`class S(str)`), `__mro__`, classes defined
  inside functions, `setattr` on classes, `__getattr__`.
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
- Unannotated parameters used as objects (`p.attr`, `with p:`): avoid
  generating numbers for them.
- Functions added or removed by the change: show sample outputs of the one
  version instead of skipping them.
- Add a per-run time budget in the browser. Large grids now sample pairs
  within the existing case budget.
- PyCG's call graph dominates the time on large repositories (18 of 446
  runs hit the 4-minute limit in the fourth pilot): cache it per commit or
  build it only for the modules a change reaches.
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
- Run the pilots (docs/PILOT.md) as a regression suite: same findings, no
  new false differences, timings.
