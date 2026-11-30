# Pilot runs on open-source code

RippleDiff was run on merged pull requests of
[python-humanize/humanize](https://github.com/python-humanize/humanize)
(MIT). The analyzed code was never executed; results come from the
static analysis and the bounded evaluator only.

## PR #173: "Fix handling of negative time deltas"

`naturaldelta` used `abs(delta.seconds)` and `abs(delta.days)`, which is
wrong for negative timedeltas (`timedelta(hours=-5)` is normalized to
`days=-1, seconds=68400`).

- Impact: `naturaldelta` modified; its caller `naturaltime` uses the result.
- Scenario `naturaldelta(timedelta(hours=-5))`: before `'a day'`, after
  `'5 hours'` (with the noted assumption that gettext returns the
  untranslated text).
- `--explore` without any scenario found the regression by itself:
  `timedelta(days=-1, seconds=86399)` gives `'a day'` before and
  `'a second'` after; `timedelta(days=-1, seconds=82800)` gives `'a day'`
  and `'an hour'`.

Making this work required: `Enum[name]`, Enum ordering through
`functools.total_ordering` and a custom `__lt__`, imports inside
functions, `try`/`except`/`else`/`finally`, float `//` and `%`,
`%`-formatting, gettext without an active locale, `isinstance` with
`datetime` and `decimal` types, `math` functions, union and string type
aliases in annotations, negative sub-day timedeltas as exploration
candidates, and exploring only the changed functions, their callers and
callees.

Still unknown in this PR: `naturaltime` (reads the clock through a
helper), `intcomma` (`str.format`, `re.sub`), and `naturaldelta` with
float seconds (`timedelta(seconds=<float>)`).

## PR #87: "intword: fix thousand decillion"

- Impact found correctly (`intword`, no callers in the package).
- Not simulated: the fix concerns values around 10^36 and the module
  constant `powers` goes up to `10**100`; the evaluator's integers are
  64-bit, and `**` is not modeled yet. Arbitrary-precision integers are
  the next gap this pilot points to.

## Second pilot: semver, dateutil, requests (13 pull requests)

Small and large merged pull requests were analyzed (none of the code was
executed). Times are for a full `analyze --explore` run.

| Project | Pull request | Changed symbols | Explored | Result |
|---|---|---|---|---|
| python-semver | #508 Version subscripts honor `__index__` | 2 | 2 | 28 same, 36 branch changed, 0 unknown: same results through a different path |
| python-semver | #498 prerelease order in `next_version` | 1 | 3 | 64 same, 64 unknown |
| python-semver | #462 `bump_prerelease` always newer (+49 lines) | 4 | 6 | 89 same, 169 unknown |
| python-semver | #258 keep `semver._deprecated.compare` (+59) | 5 | 5 | 25 same, 104 unknown |
| dateutil | yearday=366 in leap years | 1 | 33 | 828 same, 1 branch changed, 781 unknown |
| dateutil | fold in `tzfile.fromutc` | 1 | 1 | 64 same |
| dateutil | dst() for permanent DST | 5 | 21 | 215 same, 64 branch changed, 660 unknown |
| dateutil | adjacent years' TZ rules (+113) | 7 | 19 | 214 same, 846 unknown |
| dateutil | backport zoneinfo logic (+1210) | 85 | 40 | 10 same, 1557 unknown |
| requests | #7309 Content-Type parsing | 1 | 23 | 7 same, 912 unknown |
| requests | `super_len` counts encoded bytes | 1 | 26 | 192 same, 984 unknown |
| requests | #7431 header input mutability | 6 | 17 | all skipped (TypedDict kwargs) |
| requests | TLS settings in pool selection (+57) | 4 | 28 | 184 same, 1166 unknown |

Every run took 0.1-3.5 s.

Added along the way: arbitrary-precision ints and `**`; `*args`, `**kwargs`,
keyword-only parameters and call-site unpacking; functions as values,
closures, lambdas, decorators (and `functools.partial`); classmethods,
staticmethods, `type()`, `getattr`, `hasattr`; classes with custom
comparison, truthiness, length, item access, string and arithmetic
methods (with reflection, `NotImplemented` and `total_ordering`);
computed class constants; module-level type aliases and `SupportsInt`;
`dict(**kw)`, `dict.update`, `slice`, `filter`, `map`,
`sorted/min/max(key=...)`, `typing.cast`, `operator.index`; `assert`,
`del`, `with` on context managers of the analyzed code; methods as
exploration entries (`self` built by the constructor, scenario form
`{"new": "pkg.Class", "args": {...}}`); type inference for unannotated
parameters from how they are used; more str methods and walrus.

Exploration no longer stubs builtins and standard library calls it does
not model (made-up stub values produced false errors), and an error
change now means a different exception type in two comparable runs.

What remains unknown, and why:

- requests' API functions open a `Session` in a `with` block and call the
  network: a real boundary.
- dateutil's `tz` classes derive from `datetime.tzinfo` and work with
  aware datetimes, which the evaluator does not model.
- Functions that declare `global` (module caches) are not simulated.
- semver's deprecated wrappers use `inspect.currentframe()` and
  `warnings.warn_explicit`.
- Unannotated parameters sometimes receive values the code never expects
  (strings from error messages), which only produce identical errors.
