# Changelog

All notable changes are listed here. Versions before 1.0 are development milestones; nothing has been published to a package registry yet.

## Unreleased

- Fourth pilot (153 repositories, 446 pull requests): Explore synthesizes objects for parameters used through their attributes (`config.verbose`), also when the parameter is only passed on to a helper, and tries None for `=None` parameters; types inferred from iteration, `len()`, indexing, membership and string concatenation; up to 100 explored functions per run (`--explore-functions`), counting only functions that are actually explored, with a step budget per run; nested functions are explored through their enclosing function.
- Simulation: `super()` in single-inheritance classes, explicit `Base.method(self, ...)`, annotated attribute assignments and bare annotations, `metaclass=ABCMeta`, `from module import *`, builtin types, builtin exceptions and module-level aliases such as `text_type = str` as values, and `print()` (returns None). An UNKNOWN result that only says where a run stopped ("unknown predicate") now names the first value in the run that was not known.
- Exception classes of the analyzed code (`class ParseError(ValueError)`): constructible, `super().__init__(message)` and `args`, and `except` clauses that follow the class hierarchy; raised project exceptions are reported by their symbol. Classes with a typing-only decorator (`@final`, `@runtime_checkable`) are simulated; other class decorators are named in skip reasons.
- More of Python, checked against CPython by `tests/batteries/*.py` (65 cases; a module lists `CASES` and every case must give CPython's value or exception): exception objects in `except ... as e` for exception classes of the code, several arguments, `assert` messages, `KeyError` keys and the evaluator's own errors with CPython's wording; `isinstance(e, ValueError)` on them; iteration, `in` and `len()` of Enum classes; `field(default_factory=...)`; class-body method aliases (`__radd__ = __add__`); `sum()` of objects; NamedTuple `_replace`/`_asdict`; generator expressions with other arguments (`max(gen, default=0)`, `sorted(gen, key=f)`, `dict(gen)`); `{**d}`; slice assignment; `list.sort(key=..., reverse=...)`; builtins as values (`key=len`, `map(str.strip, xs)`); `pow`, `hex`, `oct`, `bin`, `chr`, `ord`, `dict.fromkeys`; int/float `bit_length`, `bit_count`, `is_integer`; more `math` (`log`, `exp`, `pow`, `isclose`, `fsum`, `factorial`, `comb`, `perm`, `prod`, `gcd`, `hypot`, ...); f-string `{x=}` and nested specs (`{x:>{width}}`); `str.format` fields with `[key]` and `.attr`; float specs with a precision and no type (`.3`); `expandtabs`, `startswith`/`endswith` with start/end; more `strftime` directives; lambda defaults bound when the lambda is created; the repr of results holding objects with a custom `__repr__`.
- More CPython batteries: edge cases and errors of builtins, str, formatting and numbers (265 cases), statements and calls (54), module constants, Enum definitions and Decimal (8). Added along the way: `Decimal ** int`, bitwise, boolean, conditional and comparison expressions in module constants, Enum members with tuple values, nested fields in `str.format` specs (`"{0:{1}}"`), ranged `tuple.index`, `str.replace("", ...)`, underscores in `float()` strings, int to a negative power, `float()` of big ints, CPython's errors for invalid format codes. Explore tries two generic texts (`"Ab c"`, `" x1 "`) for every `str` parameter, so case, strip and split changes show.
- Fixed: `str.split(None, n)`/`rsplit(None, n)` dropped the whitespace kept in the last part, slicing a `range` raised `TypeError`, unary `+` on a Decimal, big int or timedelta raised `TypeError`, `x in obj` with a custom `__contains__` on a class with comparison methods was unknown.
- Fixed: `repr()` of a float with an exponent (`1e+20`, not `1e20`), `f"{obj!r}"` quoting a custom repr, and `isinstance` of an exception object against a builtin exception class.
- Fixed: a class without its own `__init__` and with a base outside the analyzed code raised `TypeError` when constructed with arguments; it is now UNKNOWN.
- Fixed: a stack overflow when copying or serializing values that refer to themselves; a dict with the single key `"int"` or `"new"` was read back as a marker.
- Explore uses deterministic pairwise sampling on large grids, replays concrete return changes through resolved caller arguments in the CLI, and can generate field-based scenarios for some otherwise unavailable method receivers.
- Explore honors explicit external assumptions from scenarios while keeping changed project implementations in the comparison.
- Analysis schema 0.6 adds `same_error` to Explore counts and cases. `output_changed` compares returned values, and runs that raise the same exception type have a separate classification. Explore reports why unsupported methods and functions excluded by its budget were skipped.

## 0.5.0

- Release preparation: README rewritten as the PyPI description (badges, install, quick start, absolute links), `docs/SIMULATION.md` (the simulation subset), `docs/RELEASING.md`; PyPI metadata (classifiers, project URLs); the release workflow builds an sdist and can publish to PyPI with trusted publishing after approval of the `pypi` environment; a CI job reports line coverage (77%).
- More of Python, checked against CPython (a 26-case battery): `str.format`, `format()` and the format spec mini-language, bitwise operators, `divmod`, `reversed`, `int(s, base)`, `round` with negative ndigits, more list/dict/tuple/str methods, starred assignment, caught exception objects (`str(e)`, `type(e).__name__`, `raise e`).
- Third pilot (10 projects, 20 pull requests, docs/PILOT.md). Fixed: stale container state could give wrong known values (now unknown), nested function defaults, a stack overflow on objects that refer to each other, false differences for renamed functions and for runs that stop at an unknown value; exploration skips tests, examples and functions present in one version, explores changed functions first, has a step budget, and stubs calls into project code whose result is unknown (the real call stays an option). The report shows exploration right after the graph, explains how values are chosen, lets the reviewer pick 64, 256 or 1024 cases per function, and escapes results that print alike but differ.
- Second pilot (semver, dateutil, requests; 13 pull requests, docs/PILOT.md): methods as exploration entries and `{"new": ...}` scenario objects, lambdas, `functools.partial`, `slice`/`filter`/`map`/key functions, `assert`/`del`/`with`, computed class constants, type aliases; exploration no longer stubs unmodeled builtins, and error changes compare exception types.
- First pilot on open-source code (docs/PILOT.md): humanize PR #173's regression is found by exploration alone. Added along the way: `try`/`except`/`else`/`finally`, imports inside functions, `Enum[name]` and Enum ordering via `total_ordering`/`__lt__`, float `//` and `%`, `%`-formatting, gettext without a locale (noted as an assumption), `math` functions and constants, `isinstance` with datetime/decimal types, union and string type aliases in exploration, sub-day negative timedeltas as candidates; exploration covers only changed functions, their callers and callees. Checked against CPython (26 cases).
- `decimal.Decimal` (28-digit default context, CPython exponent rules, `quantize` with all rounding modes) and naive `date`, `datetime`, `timedelta`; constants of these types; scenario values, exploration candidates (boundaries from constants and offsets) and clock calls as stub dimensions; editor fields. Checked against CPython (25 cases). New dependencies: `num-bigint`, `num-integer`, `num-traits` (MIT/Apache-2.0).
- Objects: dataclasses, NamedTuples and plain classes (constructors, attributes, methods, properties, class constants, inheritance, `isinstance`), scenario objects `{"object": ..., "fields": ...}`, exploration of record parameters field by field, and object fields in the report editor; slice bundles include the methods of classes a function names. Checked against CPython (21 cases).
- Lists, tuples, dicts, ranges, `for`/`while` loops, comprehensions and the common builtins and methods on them, with Python aliasing; container module constants; container scenario values (JSON arrays, objects, `{"tuple": ...}`, `{"dict": ...}`), exploration of `list[T]`, `tuple[...]`, `dict[K, V]`, and JSON fields in the report editor. Checked against CPython 3.13 (30 cases). One list of simulated calls is shared by exploration and the report.
- `int()`, `float()`, `bool()`, `round()` (with ndigits), f-strings (`!s`, `!r`, specs `d` and `.Nf`) and `Literal[...]` annotations in exploration; checked against CPython.
- Module constants: top-level names assigned once to constant expressions are known values in simulation (also through imports) and boundaries in exploration; reassigned, `global` or deleted names stay unknown, as do locals read before assignment.
- `str` values and Enum members in the evaluator, scenarios, exploration and the report editor: comparisons, `is`, `in`, `len`, `str`, ASCII str methods; Enum classes, members (`auto()`, aliases), `.name`, `.value` and `Class(value)` resolved through imports without running code. Checked against CPython (31 cases). Typed values gain `text` (str) and `symbol` (Enum member). New fixture `fixtures/orders/` (an Enum condition widened in a helper).
- Input exploration: `analyze --explore` (and the report button "Explore all functions") generates values for every function of a change set (boundary numbers from the code and their neighbours, defaults, stub values), runs each case on both versions and lists the cases where the output, a branch or an exception differs, with the input values that trigger them. Schema 0.5 adds `explorations`; `--explore-cases <n>` caps cases per function (default 64).
- Callees in `impacts`: functions after the changed one that receive the changed value; value flow now starts from every changed node, not only returns.
- Pipeline fixture: a change in the middle of a call chain (`fixtures/pipeline/`, checked against CPython by `check_oracle.py`).
- `summary.md`: compact Markdown with one section per change set and small sanitized Mermaid diagrams, for pull request comments and CI job summaries; `--artifact-url` links the report.
- `--strict`: exit code 5 when the analysis is partial (reports are still written).
- CI examples for GitHub Actions and Jenkins (`examples/ci/`); repository CI and a manual release build workflow (no publishing).
- Python wheels with Maturin (`bindings = "bin"`), with LICENSE, NOTICE and a CycloneDX SBOM.
- Reproducible report assets without local paths.
- Copyright holder recorded in NOTICE and package metadata: Yurii Abramenko.
- Open-source files: CONTRIBUTING, SECURITY, CODE_OF_CONDUCT, NOTICE, issue and pull request templates, `deny.toml`.

## 0.4.0-dev

- Offline interactive `report.html` with in-browser simulation (WebAssembly), Before/Compare/After graph, inspector, scenario editor, sweep and case filters; independent change sets with an overview page and one page per set.

## 0.3.0-dev

- Scenario simulation (`--scenario`, `scenario-template`) with paired before/after comparison.

## 0.2.0-dev

- Value and control flow, per-caller value impact, snapshot alignment and call changes.

## 0.1.0-dev

- `ripplediff analyze`: immutable Git snapshots, changed symbols, PyCG call graph with evidence, direct and transitive callers, `analysis.json`.
