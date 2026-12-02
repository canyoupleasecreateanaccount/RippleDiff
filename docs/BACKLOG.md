# Backlog

Ideas and known gaps for after v0.5, roughly by priority. Each item says
why it matters; nothing here is promised. Pilots that found an item are in
[PILOT.md](PILOT.md).

## Release

- Publish 0.5.0 to PyPI (docs/RELEASING.md): trusted publisher on pypi.org,
  `pypi` environment on GitHub, then the release workflow.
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

- Sets and frozensets (`{...}`, `set()`, `in`, `add`, set operations).
- Generators and `yield`, `@contextmanager`.
- Methods built by factories at class level (`visit_Add = binop("+")` in
  jinja).
- `global` and module-level caches.
- Exception objects for errors the evaluator raises itself (today only
  exceptions raised by the analyzed code are objects, because the evaluator's
  messages may differ from CPython's), and attributes of custom exception
  classes.
- Aware datetimes and `tzinfo` subclasses (dateutil).
- `getattr` on str and other builtin values, `hasattr` beyond objects.
- More of the standard library: `re`, `collections` (`defaultdict`,
  `Counter`, `OrderedDict`), `itertools`, `json`, `os.path` (pure parts).
- `async` functions (run as plain coroutines without an event loop).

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
- Allow more than 40 functions per CLI run. The existing budget now
  prioritizes changed functions and nearer callers, and reports omissions.
- Extend caller replay to receiver fields, local aliases, more argument
  expressions, and recursive call groups.

## Analysis

- Ambiguous call targets: pick by the receiver's runtime class when it is
  known.
- Other languages through adapters (the SDD's long-term goal).

## Quality

- Raise line coverage of the evaluator and exploration (about 70% at v0.5)
  with more CPython differential cases.
- Run the pilots (docs/PILOT.md) as a regression suite: same findings, no
  new false differences, timings.
