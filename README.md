# RippleDiff

**Status:** pre-release, milestone v0.5 (call impact, value flow, scenario simulation, interactive offline report, PR summary, CI examples and wheels). Nothing is published to a package registry yet. Research milestones R0 and R1 are complete. RippleDiff is the proposed name; package name pending maintainer approval. Licensed under [Apache-2.0](LICENSE).

Interactive Behavioral Diff for Pull Requests: trace direct and indirect Python callers, data dependencies and conditions across two Git commits. Explore before/after values with interactive inputs without deploying the target service. Rust core, local-first, no LLM, portable HTML. Future languages through adapters.

## How this project is built

RippleDiff is a vibe-coding project, and we say so openly. The design documents, fixtures, prototype and code are written largely with AI coding assistants, directed and reviewed by the maintainer. Nothing about this is hidden: commits made with an assistant carry a `Co-Authored-By` trailer.

This applies to how the tool is built, not to what it does. RippleDiff itself uses no LLM at runtime. Its results come from deterministic analysis and are checked against trusted fixtures and oracles, not taken on trust. Treat the code like any other young open-source project: read it, run the tests and report what is wrong.

## What works today (v0.5)

`ripplediff analyze` compares two commits of a local Git repository and writes `analysis.json`:

- reads both commits as immutable snapshots (no checkout, hooks or filters), in merge-base or direct mode;
- finds added, removed and modified modules, classes and functions; formatting-only edits are flagged, not counted;
- builds the call graph of each snapshot with [PyCG 2.0](https://github.com/vitsalis/PyCG), with source evidence for every call site and explicit unresolved calls;
- lists the direct and transitive callers of each changed symbol, with distance, resolution and one shortest path;
- follows the changed function's returned value through assignments, arguments (bound to the right parameter), returns, conditions and the code they guard, including implicit calls such as `__str__` in an f-string;
- tells for each caller whether the returned value reaches its code: `PROVEN`, `NONE` (fully modeled, value not used; side effects are not excluded) or `UNKNOWN` (flow not fully modeled, with the reason in `RD401` diagnostics);
- aligns nodes of the two snapshots (unchanged, modified, added, removed) and lists added and removed call relations;
- groups changed symbols into independent change sets (`change_sets` in `analysis.json`);
- on request (`--scenario`), evaluates an entry function in both versions with your inputs and stubs, records every intermediate value and branch, and compares them: `SAME`, `DIFFERENT` or `NOT_COMPARABLE`, with `NOT_EXECUTED` branches and execution status changes shown explicitly.

- writes `report.html`, one offline file with the interactive report (see below);
- writes `summary.md`, a compact Markdown summary with one section per change set and small Mermaid diagrams, for a pull request comment or a CI job summary.

It never imports or runs the analyzed code: simulation walks the syntax tree with a bounded evaluator for a small Python subset ([ADR 0002](docs/adr/0002-simulation-runtime.md)).

### Interactive report

`report.html` opens from disk in a browser with no network access and no server:

- pages: a pull request can contain unrelated changes, so changes whose impact overlaps (shared callers or shared value flow) form a change set, and each change set has its own page (`#/change/<symbol>`, linkable, browser back works); an overview lists them with callers, value flow, conditions reached and scenario results; with one change set the report opens on it directly;
- changed symbols and their callers, filtered by change status and by value flow (proven, none, unknown);
- a graph of the value flow or the callers in Before, Compare (added and removed nodes and edges marked) or After mode, with scenario values on the nodes (`30.0 → 20.0`, `False → True`);
- an inspector with the old and new source of the selected node, its id, location, call evidence and the reason when flow is not fully modeled;
- a scenario editor: change inputs and stubs, and both versions are recomputed in the browser by the same evaluator compiled to WebAssembly; results are tagged with a revision, so values of an older edit are never shown as current;
- a comparison table (differences, branches, all) and a sweep that runs a scenario for many values of one input;
- case filters on saved scenarios and sweep results: show only cases where a branch changed or the output changed;
- scenario import (loaded into the editor, never run automatically) and export as JSON;
- **Explore all functions**: one button generates values for every function on the page, runs both versions and shows, per function, how many cases changed the output, the branch or the exception; which input values trigger the changes; and each case, which opens in the editor.

The page has a Content-Security-Policy that blocks network access; repository text is embedded as inert JSON and rendered as text. It contains source code and values from the repository: share it like the code itself. `--no-html` skips it.

### Build and run

Needs Git and Rust 1.100 (pinned in `rust-toolchain.toml`, installed automatically by rustup).

```bash
cargo build --release
./target/release/ripplediff analyze --repo /path/to/repo --base origin/main --head HEAD
./target/release/ripplediff analyze --repo . --base a1b2c3 --head d4e5f6 --comparison direct --out ./report
```

Options: `--artifact-url <https URL>` (link in `summary.md`), `--strict` (exit code 5 when the analysis is partial), `--comparison merge-base|direct`, `--out <dir>` (default `ripplediff-report`; refuses directories with unrelated files), `--symbol <name>`, `--source-root <dir>` (for `src/` layouts), `--max-nodes <n>`, `--scenario <file>` (repeatable), `--graph scope|full` (default `scope`: only the symbols in scope and their direct callees), `--explore` (generate cases for every function in scope, see below), `--explore-cases <n>`, `--no-html`.

Exit codes: `0` report written (the analysis may be partial, see `completeness`), `2` invalid input (repository, refs, missing merge-base, output directory, scenario), `3` analysis failure, `4` report write failure, `5` analysis partial with `--strict`. A zero exit code is not a statement that the change is safe.

### Install

No release has been published yet. Build from source with `cargo build --release`, or build a wheel with [Maturin](https://www.maturin.rs/) (`pip install maturin && maturin build --release`) and `pip install` it: the wheel contains the `ripplediff` executable, LICENSE, NOTICE and an SBOM, and needs neither Rust nor Node. Wheels have been built and smoke-tested on Linux x86_64 so far; `.github/workflows/release.yml` builds and smoke-tests the other platforms on demand and never publishes.

### In CI

`examples/ci/github-actions.yml` runs RippleDiff on `pull_request` with a read-only token (no `pull_request_target`), uploads the report directory as an artifact and appends `summary.md` to the job summary. `examples/ci/Jenkinsfile` does the same in a multibranch pipeline. Both pin the tool version; the analyzed code is never executed.

The output format is described by [`docs/schema/analysis.schema.json`](docs/schema/analysis.schema.json) (schema 0.4, unstable before 1.0). Node ids follow [ADR 0003](docs/adr/0003-stable-node-ids.md).

Try it on the checkout fixture:

```bash
fixtures/checkout/make_repo.sh /tmp/checkout-repo
./target/release/ripplediff analyze --repo /tmp/checkout-repo --base HEAD~1 --comparison direct --out /tmp/checkout-report
```

### Scenarios

A scenario names an entry function, its inputs and stubs for calls that cannot be simulated ([`docs/schema/scenario.schema.json`](docs/schema/scenario.schema.json)):

```json
{
  "scenario_version": "0.1",
  "id": "checkout-30",
  "entry": "shop.api.checkout",
  "inputs": {"price": 100.0, "discount": 0.30},
  "stubs": {"shop.external.get_fee": 2}
}
```

`ripplediff scenario-template --repo . --base origin/main --entry shop.api.checkout` writes a skeleton with the entry's parameters and the boundary calls that need a stub (`FILL_ME` placeholders). Run scenarios with `analyze --scenario <file>`; results are in `scenario_runs` of `analysis.json`, one line per scenario on stdout.

Rules: integers bind as `int`, numbers with a decimal point as `float`. Inputs are shared by both versions unless `inputs_before` / `inputs_after` override them. A parameter without input uses its literal default; otherwise it stays unknown, never invented. A call without a stub to code outside the subset makes dependent values `UNKNOWN`; independent values stay valid. Stubs and defaults are listed as assumptions. The checkout fixture has four ready scenarios in `fixtures/checkout/scenarios/`.

### Exploration

`analyze --explore` writes scenarios for you. For every function of each change set it builds values per parameter from the annotation and the code: numeric literals the function and its callees compare against, their neighbours (`9, 10, 11` for `qty > 10`), literal defaults, and `0`, `1`, `-1`; calls that cannot be simulated get a few stub values (values from `--scenario` stubs stay fixed). Small grids run in full, larger ones as one-factor-at-a-time plus a seeded sample, at most `--explore-cases` cases (64) per function, so the output is deterministic. Each case is marked `output_changed`, `branch_changed`, `error_changed` or `unknown`. Values are generated for `int`, `float`, `bool`, `str` (strings the code compares against first), Enum classes (every member), `Literal[...]` (exactly those values), `list[T]` / `Sequence[T]`, `tuple[...]`, `dict[K, V]` (a few small containers from the element values), dataclasses and NamedTuples (field by field, as `order.status`, `order.total`, ...), `Decimal` (constants of the code and one unit of their last digit either side), `date` / `datetime` / `timedelta` (constants and offsets the code adds, a day or second either side), `Optional[...]`; calls to the clock become stub dimensions / `T | None` (adds `None`) and unannotated parameters; functions with other parameter types, `*args` or methods are listed as skipped. The report runs the same exploration in the browser with the button "Explore all functions".

Simulation subset: `int`, `float`, `bool`, `None`, `str`, Enum members, `list`, `tuple`, `dict`, `range`, `decimal.Decimal`, `datetime.date`, `datetime.datetime`, `datetime.timedelta` and instances of classes from the analyzed code; arithmetic, comparisons (chained), `is`/`is not`, `in`/`not in` (literal tuples, lists and sets, and substrings), `not`, `and`/`or`, conditional expressions; assignments (`=`, `+=`, annotated, tuple unpacking, `x[i] = v`, `d[k] += 1`); `if/elif/else`, `for` and `while` (with `break`, `continue`, `else`; bounded by the step budget), `return`, `raise`; list and dict comprehensions, and generator expressions passed to `sum`, `min`, `max`, `any`, `all` (lazily), `sorted`, `list`, `tuple`, `str.join`; indexing, slicing, `in`; list methods `append`, `extend`, `insert`, `pop`, `index`, `count`, `copy` and dict methods `get`, `keys`, `values`, `items`, `pop`, `setdefault`, `update`, `copy`, with aliasing as in Python; calls to functions in the snapshot with positional, keyword and literal-default arguments; `min`, `max`, `abs`, `len`, `str`, `int`, `float`, `bool`, `round`, `sum` (CPython 3.12+ compensated float summation), `any`, `all`, `sorted`, `list`, `tuple`, `dict()`, `range`, `enumerate`, `zip` (also with ndigits, half to even like CPython); f-strings with `!s`/`!r` and the format specs `d` and `.Nf`; str concatenation and repetition and the ASCII methods `lower`, `upper`, `strip`, `lstrip`, `rstrip`, `startswith`, `endswith`, plus `split`, `replace`, `join`. Module constants (a top-level name assigned once to a literal or an expression of literals and earlier constants, never `global` or deleted) are read directly or through imports, and exploration uses them as boundaries. Enum classes (`Enum`, `IntEnum`, `StrEnum`, `int`/`str` mixins) are found in the code without running it: literal and `auto()` members, aliases, `.name`, `.value`, `Class(value)`, imports and re-exports. In a scenario a str is a JSON string, a list a JSON array, a dict a JSON object (or `{"dict": [[key, value], ...]}` for non-str keys), a tuple `{"tuple": [...]}` and a member `{"enum": "pkg.module.Class.MEMBER"}`, looked up in each version. Module constants may be lists, tuples and dicts; a name changed in place anywhere in its module is not a constant. Classes: `@dataclass` (generated `__init__`, `__eq__`, `__repr__`, `frozen`, `order`, literal defaults, `__post_init__`), `NamedTuple` (a tuple with named fields) and plain classes whose `__init__` runs in the evaluator; attributes, methods, `@property`, `@staticmethod`, class constants, single inheritance and `isinstance`. Classes with custom comparison, truthiness or attribute dunders, metaclasses, other decorators or unknown bases stay `UNKNOWN`. In a scenario an instance is `{"object": "pkg.models.Order", "fields": {...}}`: attributes are set directly and `__init__` does not run (dataclass defaults fill missing fields). `Decimal` follows the default context (28 digits, `ROUND_HALF_EVEN`) with exponents kept as in CPython (`1.10 + 2.2 == Decimal('3.30')`), `quantize` with any `ROUND_*` mode, `normalize`, `round`, `int`, `float`, `str` and `.Nf` formatting; constants such as `VAT = Decimal("0.20")` are read. Dates are naive (no time zones): construction and validation, arithmetic with `timedelta`, comparisons, attributes, `weekday`, `isoformat`, `fromisoformat`, `replace`, `strftime` with `%Y %m %d %H %M %S %f`, `total_seconds`. The clock (`date.today()`, `datetime.now()`) is never read: give it a stub named `datetime.date.today` or `datetime.datetime.now`. In a scenario: `{"decimal": "1.10"}`, `{"date": "2024-01-31"}`, `{"datetime": "2024-01-31T10:00:00"}`, `{"timedelta": {"days": 1, "seconds": 30}}`. Sets, `try`/`with`, lambdas and other methods are outside the subset and give `UNKNOWN` with a reason (stub a method to supply its value). Semantics are tested against CPython.

### Developing the report

The report embeds generated assets from `assets/report/`: `app.js` and `app.css` (built from `frontend/`, React + React Flow + dagre) and `simulator.wasm` (built from `wasm/`, the evaluator for wasm32). After changing the evaluator, the slice bundle or the frontend, run `scripts/build-report-assets.sh` (needs the `wasm32-unknown-unknown` Rust target, Node.js and npm) and commit the outputs. The browser test (`tests/report.rs`, `tests/e2e/report.e2e.mjs`) checks that simulation in the page equals the native run, so a stale asset fails it.

### Known limitations of v0.4

- Python only. Dynamic dispatch, `getattr`, dynamic imports and calls into code outside the snapshot appear as unresolved or external, never as guessed targets.
- Value flow starts from all returns of a changed function, not only the changed expressions.
- Object state is not tracked: a value written to an attribute or container is used (`PROVEN`) but not followed further, and the function is reported in `RD401`. Comprehensions, lambdas, `global`, `match` and `:=` are approximated or not modeled and also reported.
- A value passed to code outside the snapshot (for example a logging call) is a boundary; the call's result is assumed to possibly depend on it (`POSSIBLE`).
- Reports grow with the scope: one changed helper with 208 callers in a 34k-line package gives a 26 MB `analysis.json` and a 35 MB `report.html` (which still opens in about a second; the graph shows the 100 nearest nodes by default).

## Repository map

- [SDD](docs/SDD.md): V1 design baseline; [roadmap](docs/ROADMAP.md); [test plan](docs/TEST_PLAN.md); [open-source policy](docs/OPEN_SOURCE.md).
- [ADRs](docs/adr/): engine selection (0001), simulation runtime (0002), stable node ids (0003).
- Research: [reuse audit](research/REUSE.md), [R0 report](research/r0/REPORT.md) (static analysis engines), [R1 report](research/r1/REPORT.md) (simulation runtime).
- `fixtures/checkout`: synthetic fixture with a trusted oracle (`python fixtures/checkout/check_oracle.py`).
- `prototype/report.html`: hand-authored UI concept, not generated output.

Do not represent this repository as a released package or publish packages before the release gates in the roadmap are met.
