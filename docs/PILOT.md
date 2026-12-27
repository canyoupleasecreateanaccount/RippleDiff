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

Since then: calls whose result is unknown (requests' `Session`) become
stub dimensions in later Explore rounds, the real call staying one of the
options, and unannotated parameters only receive strings the code compares
against.

## Third pilot: ten projects of different kinds

A medium and a large merged pull request from each of ten projects, chosen
to cover different kinds of code. All 20 runs succeed, in 0.5 to 15 s with
`--explore` (rich's base analysis alone takes 7 s: the call graph covers
the whole repository).

| Project | Kind | Medium PR | Large PR |
|---|---|---|---|
| click | CLI framework | #3902 help line wrapping | #3641 option flag management (389 lines) |
| rich | terminal rendering | #4006 grapheme fix | #3195 box definitions (344 lines) |
| httpx | HTTP client | #3373 URL percent escaping | #3394 0.28 upgrade path (333 lines) |
| marshmallow | validation | #2937 IDN e-mails | #2733 version 4.0 (1266 lines) |
| flask | web framework | #5928 teardown callbacks | #5812 merged app/request context (820 lines) |
| arrow | dates | #1224 humanize month limits | #956 dehumanize (224 lines) |
| more-itertools | iterators | #1248 numeric_range membership | #1150 version 11.0.2 (255 lines) |
| tqdm | progress bars | #1493 | #1108 (225 lines) |
| jinja | templates | #1465 case-insensitive groupby | #1389 unified decorators (470 lines) |
| sqlparse | SQL parser | reindent offsets | stack-based statement splitter |

What Explore reported, after the fixes below:

- **arrow #956**: `BengaliLocale._ordinal_number(2)` returns `'2য়'` in both
  versions, but the bytes differ (a precomposed character became a base
  plus nukta). Real: the PR changed the locale data. The report now escapes
  results that print alike.
- **marshmallow 4.0**: `Nested.__init__` checks `only` before `exclude`
  (different error message for the same input), and `Field.__init__`
  rejects a non-callable `validate`. Real changes in validation.
- **httpx 0.28**: `create_ssl_context` handles `cert` differently. Real.
- **jinja #1389**: `contextfilter` sets a different attribute. Real.
- **rich #3195**: no behavior change. Correct: the PR rewrote string
  literals with the same values.

Fixed because of this pilot:

- **Wrong values from stale state.** `out.append(x)` with an unknown `x`
  left `out` as it was, so a function could return a wrong known list.
  Now a mutation with an unknown value, a statement call with an unknown
  result, or a function that stops after receiving a mutable object makes
  the result unknown.
- Defaults of nested functions are evaluated when the `def` runs
  (`def getter(val, x=x)` inside a loop).
- Objects that refer to each other (flask's app and context) overflowed the
  stack when compared.
- False differences: function objects compared by name (a rename), and
  "branch changed" for runs where one version stopped at an unknown value.
- Explore ran the projects' own tests (`tests/`, pytest functions); it now
  skips tests, examples and benchmarks, explores changed functions first,
  skips functions that exist in only one version, treats `Any` as
  unannotated, never stubs `__init__` and other dunders, and stops a
  function after a step budget.
- A builtin exception is never caught by an exception class of the
  analyzed code.

What remains unknown, and why: functions built by factories at class level
(jinja's `visit_Add = binop("+")`), `@contextmanager`, async code,
generators, parameters typed with classes whose constructors take other
complex objects (click's `Context`, httpx's `Client`), and values that
depend on attributes of objects Explore cannot build.

## Fourth pilot as a regression suite: 153 projects, 446 pull requests

`scripts/pilot/picks.tsv` lists 446 merged pull requests from 153
open-source Python projects (up to three per project, small to large).
`scripts/pilot/run.sh` clones each project shallowly, runs
`analyze --explore` on every listed commit (the analyzed code is never
executed) and keeps one JSON summary per run; `scripts/pilot/check.py`
compares two such result directories:

```sh
scripts/pilot/run.sh target/release/ripplediff /tmp/pilot-base 3
# ... change the evaluator, rebuild ...
scripts/pilot/run.sh target/release/ripplediff /tmp/pilot-new 3
python3 -I scripts/pilot/check.py /tmp/pilot-base/results /tmp/pilot-new/results
```

`check.py` prints the case totals over the runs both sides share, the
UNKNOWN share (UNKNOWN cases over all compared cases) and the top causes of
UNKNOWN cases, and exits with 1 on a regression: a run that now fails or
times out, a run with more output or error changes (look at each one: a
new difference is false until the code says otherwise), or an UNKNOWN share
that rose by more than half a point. A full run takes about an hour with
three jobs and a 150 s limit per run (`PILOT_TIMEOUT`).

What the suite showed so far (UNKNOWN share; output/error changes):

| Run | UNKNOWN | Output changes | Error changes | Notes |
|---|---|---|---|---|
| run8 | 52.7% | | | before the read-only call and platform work |
| run10 | 61.7% | 835 | 2321 | inputs that cannot be built counted as unknown |
| run11 | 45.7% | 504 | 1231 | same build error on both sides is the same error; lazy unknown attributes |
| run13 | 51.2% | 504 | 1208 | false `AttributeError`s removed (function and class attributes), which were counted as same errors |
| run14 | 50.7% | 504 | 1208 | stopped callees that only store attributes, object iterators, function attributes, enum and platform constants |
| run15 | 49.6% | 505 | 1208 | module names computed from their expressions, modules as values, tuple constants, Python 2 guards; the new output change (boltons `pluralize`) is real |
| run16 | 47.2% | 537 | 1208 | stopped constructors keep their object, lazy stateful generators, `@contextmanager`, `re.escape`, `NewType`, `sys.exit`; the new changes (websocket-client exception text, sanic exceptions) are real |
| run17 | 45.7% | 573 | 1173 | the `re` module, environment call stubs, `inspect` predicates, `functools.wraps`, awaited stubs; of the new changes, python-fire (a stub on one side only) and boltons `isoparse` (`tzinfo=`) were false and are fixed, the others real |
| run18 | 45.3% | 518 | 807 | `bytes`, `str.encode`/`bytes.decode`, typed builtin exceptions; a stub on one side only is unknown (366 fewer error changes); the new error changes (websocket-client close frames and address errors) are real |
| run19 | 44.7% | 518 | 807 | decorators of the analyzed code, `@contextmanager` entries, dict inputs for parameters used with `.get`/`.items`, `__name__`/`__file__` |
| run20 | 44.2% | 518 | 807 | `inspect.signature`, `MappingProxyType`, `sys.exc_info`, `six`, a guard for PyCG crashes |
| run22 | 43.3% | 527 | 850 | type unions (`int \| None`), `match` statements, keyword arguments of str methods, `namedtuple()`, `cached_property`, `map()` over several iterables, module `__doc__`, `time.sleep`; constructor parameters only one version has stay at their default. Of the new changes, isort (`**interface` replaced by named parameters, 64) and vcrpy (a new keyword the old version cannot receive, 51) were false and are fixed; sanic `MethodNotAllowed(allowed_methods=None)` and connexion `clone()` are real |
| run23 | 43.6% | 527 | 554 | inputs no named parameter takes go to `**kwargs`; parameters with a default only one version has stay at their default; a case where one side finishes past an unused unknown value and the other raises is unknown (296 fewer error changes, now counted as unknown: +0.3 points) |

Most false differences the suite found were fixed (generators of bound
methods compared by identity, constructor keywords added by the new
version, dunder attributes of objects, non-constant class attributes);
checking the remaining output and error changes against the code is part
of every run. The largest causes of UNKNOWN cases are callees that stop
after receiving an object and may change it in ways other than storing
its attributes, calls into libraries outside the analyzed code, generators
that change state and are not read whole at once, and receivers of
methods Explore cannot build. Since run16 the timeout per run is 150 s.

## Fifth pilot: 110 other projects, 330 pull requests

110 open-source Python libraries that are not in the fourth pilot, three
random merged pull requests each (8 to 900 changed Python lines outside
tests and docs). With the build of that time: 372,546 explored cases,
UNKNOWN share 44.4%; 3 runs crashed (`rc=101`: pydantic's call graph made
PyCG fail; now an error with exit code 3) and 8 timed out. Rerun with the
current build: 387,142 cases, UNKNOWN 44.1%, no crashes, 5 timeouts. The
rerun found one crash this branch had introduced (`os.path.expanduser`
passed as a value, nltk) and 12 false error changes (PyMySQL: an unknown
`struct.unpack` result that only reaches `print`), both fixed.

The largest causes there: names that are neither locals nor module
constants (17.5k cases), several possible call targets (11.9k), calls into
libraries outside the analyzed code (10k), `__import__` (8k, one project),
instances of classes outside the subset (7.2k) and methods that need an
object Explore cannot build (6.4k).

## Sixth pilot: 1,000 projects, 1,852 pull requests

1,000 Python repositories from GitHub search results of different sizes
and topics (applications, research code, bots, plugins and libraries, not
only well-known packages), two random merged pull requests each with the
same limits. 948 repositories gave at least one run (42 had no matching
pull request, the clone failed for none); 1,852 runs, 491 of them without
explored cases (no changed function Explore can call), 49 timeouts at
120 s, 4 runs with exit code 2, no crashes.

| Outcome | Cases | Share |
|---|---|---|
| same | 179,778 | 14.9% |
| same error | 436,136 | 36.2% |
| output changed | 2,586 | 0.2% |
| branch changed | 10,660 | 0.9% |
| error changed | 1,938 | 0.2% |
| unknown | 573,785 | 47.6% |

1,204,883 explored cases; UNKNOWN share 48.0%, median per repository
51.5%; 171 of 811 repositories with explored cases are at or below 30%.
Application code reaches outside the analyzed code far more often than
the libraries of the earlier pilots, which is why the share is higher.
The top causes of UNKNOWN cases (cases, repositories):

| Cause | Cases | Repos |
|---|---|---|
| boundary call without a stub (requests, torch, subprocess, ...) | 63,662 | 352 |
| name that is neither a local nor a module constant (mostly `torch`, `np`, `pd` imported inside functions or conditionally) | 63,468 | 409 |
| decorator `@X(args)` from outside the analyzed code | 39,231 | 142 |
| method that needs an object Explore cannot build | 29,100 | 201 |
| unresolved call target | 25,516 | 260 |
| input that one version cannot build (a new constructor keyword) | 22,821 | 61 |
| `super().__init__` into a base class outside the analyzed code | 20,247 | 108 |
| unknown comparison | 17,064 | 203 |
| module-level value that may change at import time | 15,497 | 128 |
| several possible call targets | 15,429 | 109 |

Fixed after the pilot: inputs one version cannot build (constructor and
entry parameters with a default only one version has stay at their
default), keyword arguments of str methods (7.8k cases), `with` on an
unknown stub result (5.2k), type unions, `match` statements, module
`__doc__`, `time.sleep`, `collections.namedtuple()`, `cached_property`
and `map()` over several iterables. A rerun of 200 random repositories
of the pilot (393 shared runs) went from 50.4% to 48.6% UNKNOWN; its new
output and error changes (Qwen-MM-Plugins backends, a new `StealthMode`
field in Twitch-Channel-Points-Miner's `BetSettings`, UFO's shell receiver)
are real.


## Rerun of all pilots: 1,667 projects, 3,291 commits

Every repository of the earlier pilots, one or two pull-request commits
each, against the parent commit with `--explore`, 150 s per run. The
first run found the problems fixed in the changelog under "found by a
pilot on 1667 repositories"; the second ran the fixed build on the same
commits.

| | First run | After the fixes |
|---|---|---|
| Finished (exit code 0) | 3,204 | 3,244 |
| Timeouts at 150 s | 78 | 43 |
| PyCG internal error (exit code 3) | 3 | 0 |
| Killed (out of memory) | 6 | 3 |
| UNKNOWN share | 43.0% | 41.2% |
| UNKNOWN with results that hold outside values | 67.5% | 67.0% |
| Runs with changes and no exploration | 681 | 641 |
| Output / error changed cases | 4,770 / 4,114 | 4,731 / 2,741 |
| Runs with output or error findings | 274 | 269 |

The error changes fell by a third, almost all of it oauthlib's
`raise self._must_implement(...)`, a false difference. Checked by hand
after the fixes: lsassy, detect-secrets, youtu, AutoCVE and
gaussian-splatting show real changes; FinRobot, lnbits and an arxiv slice
were false and are fixed. The remaining problems (memory of the static
phase, timeouts, the time budget, doubtful findings) are in
[BACKLOG.md](BACKLOG.md).

Three runs needed more memory than the pilot gave: datalad, where PyCG
gave 858 possible targets for every decorated test and the report was
2.3 GB (88 MB after the target cap), and openmed and GPTQModel (about
50 MB of Python each), which needed 7.5 to 12.8 GB: PyCG and the
indexed commits themselves. With `--pycg-cap auto` and a faster mapping
of call sites both finish in under four minutes in about 7 GB.

## Seventh pilot: 100 FastAPI and ML projects, 200 commits

An outside review said RippleDiff fits FastAPI services and ML code
poorly: framework dependencies and `getattr` make every report partial,
and inference code ends in UNKNOWN. 100 repositories from GitHub search
(51 FastAPI services, 28 ML projects, 21 both), two merged pull-request
commits each, run against the parent commit with `--explore`, 150 s per
run. The first run used the build before the "partial only for what
concerns the change" work; the second ran the fixed build on the same
commits.

| | First run | After the fixes |
|---|---|---|
| Finished (exit code 0) | 196 | 196 |
| Timeouts at 150 s / killed (out of memory) | 3 / 1 | 4 / 0 |
| Static analysis complete | 13.5% | 30.0% |
| Explored functions of those in scope | 28.3% | 29.4% |
| UNKNOWN share | 44.8% | 42.3% |
| UNKNOWN with results that hold outside values | 76.3% | 75.7% |
| Runs with changes and no exploration | 48 | 48 |
| Output / error changed cases | 510 / 7 | 574 / 71 |
| Runs with output or error findings | 10 | 11 |
| Median run time | 4.7 s | 4.3 s |

By group after the fixes, FastAPI runs are complete in 31.4% (UNKNOWN
43.8%), ML runs in 25.0% (41.6%), runs that are both in 33.3% (39.7%).
What made a run partial (runs; a run can have several reasons):

| Reason | First run | After the fixes |
|---|---|---|
| value flow not fully modeled in a function the changed values reach | 168 | 46 (match, `global`, `nonlocal`, loops without a fixpoint) and 107 (a changed value written to an attribute or item) |
| unresolved call sites that use the name of a changed function or a caller | 107 | 81 |
| call sites in changed functions PyCG could not narrow down | 10 | 11 |

Most of the first column were attribute writes, `:=` and `del obj[k]`
anywhere in a reached function, and unresolved calls on values from
outside the analyzed code whose method name happened to match a changed
function or a caller. The flow now follows `:=` and `del`, an attribute
write makes the report partial only when it stores a changed value, and
calls on outside values are notes. A partial report names the functions
and call sites that make it partial.

All 12 runs with findings in either run were checked by hand. Real:
basic-memory messages, Telegram-Stremio chunk size, lean-explore
`ApiClient(api_key=None)` no longer raising, the snntorch device,
Facial-Emotion `strip`, a new `rdap` key in Prism-platform's scan result,
`passage` and `has_passage` added to rubbish's `TopicOut` response,
PanWatch `Source` to `Evidence` objects, solvent `WebhookLog.record`
returning `False` instead of `None`, cp_measure's featurizer config that
now records `{"precision": "input"}`, and modelstore's
`GensimManager.load`, which raised `NotImplementedError` and now reads
`meta_data["model"]` (the explored `{}` makes that a `KeyError`). False
and fixed: ollama-herd, where a result object that only gained an
attribute next to an outside `ort.InferenceSession(path)` was an output
change. PanWatch's `gather_sources`, cp_measure and modelstore are
functions only the fixed build explores.

Fixed after the first run: `async with` on `@asynccontextmanager`
functions and on outside objects, `json.loads` of bytes and outside
values, a logger configured at import time, bare `dict` parameters
explored with the keys the function reads, and nested objects that only
gained an attribute next to outside values. What the pilot showed was still
missing (new code with no old version, module- and class-level changes,
changed tests, framework types passed on, factory-nested routes) is the
next section. An earlier version of this section gave 13 runs for
attribute writes: the count grouped reasons by their text, which names
the functions, and kept the 15 most common texts only.

### Rerun with what the pilot found missing

The same 200 commits with the build that runs new code alone, describes
module-, class-level and test changes, gives framework-typed parameters
outside values, runs factory-nested routes with the factory's variables,
narrows names of unresolved calls by signature and receiver class and
follows `match`, `global` and `nonlocal` in the value flow. Explorations
of new code are counted apart: their cases have nothing to compare.

| | Before | After |
|---|---|---|
| Finished (exit code 0) | 196 | 197 |
| Timeouts at 150 s / killed (out of memory) | 4 / 0 | 2 / 1 (HARTOS, as in the first run) |
| Static analysis complete | 30.0% | 34.5% |
| Explored functions of those in scope (new code apart) | 29.4% | 37.8% |
| UNKNOWN share (new code apart) | 42.3% | 47.2% |
| Runs with changes and no exploration (new code counts) | 48 | 29 |
| Output / error changed cases | 574 / 71 | 677 / 103 |
| Runs with output or error findings | 11 | 13 |
| Median / 90th percentile run time | 4.3 s / 42 s | 4.6 s / 46 s |

On the 196 runs both builds finished:

- `partial` for constructs the flow does not model: 46 runs, now none.
  Unresolved calls that use the name of a changed function or caller:
  82 runs, now 76, with 26% fewer such call sites. What is left are
  calls on receivers without an annotation (`self.client.select(...)`,
  `model.fit(x)`). Attribute writes of changed values: 107 runs, now
  108, the main reason left (49 runs are partial for it alone).
- New code: 592 new functions in 102 runs ran alone on 21,959 cases;
  11,092 return a value, 5,665 raise (in 154 functions: `TypeError` 40,
  `ValueError` and `AttributeError` 22, `KeyError` 15, `HTTPException`
  12), 5,202 are UNKNOWN.
- Module and class bodies: 589 skipped explorations in 134 runs list the
  changed names with old and new values; 235 name the functions that
  read them.
- Tests: 1,673 changed tests and helpers in 111 runs describe their
  checks; 152 call a function the same commit changes, 16 removed a
  check, 10 changed an expected value.
- Functions skipped as "nested, explored through" the enclosing
  function: 869, now 426; parameters of framework types (`Request`,
  `ForumTopic`) no longer skip a function.
- More explored functions use more of the budget: the 60-second time
  budget or the 100-function limit stopped exploration in 11 runs (7
  before).

The three new findings were checked by hand, all real: rubbish's
`_topic_out` now returns `TopicOut` with `has_passage=False` (it takes a
`ForumTopic`, skipped before); alphadesk's `api_data_vendors(request)`
adds `'official': True` to each vendor (a `Request` parameter, skipped
before); creatorhub's `fetch_videos.on_response`, a callback nested in
`fetch_videos` and run with its variables now, moved the URL checks and
`data.get(...)` out of a `try: ... except Exception: pass`, so an error
there now propagates. The input that shows it (`resp.url` a number) is
not one Playwright gives, but the narrowed `try` is real. The run also
found that `"x" in 0` raised `TypeError` with another message than
CPython's (`argument of type 'int' is not iterable`); fixed.

### The causes of UNKNOWN

The same 200 commits, fifteen more times, each run after fixing the most
common root causes of the last one: the first cause of each UNKNOWN case
(see "When state becomes unknown" in SIMULATION.md), grouped by its text
with names and numbers left out. On the 197 runs every build finished,
new code apart:

| Build | UNKNOWN share | Output / error changed cases |
|---|---|---|
| After the rerun above | 47.3% | 677 / 103 |
| The first cause kept through callees and module values | 46.9% | 677 / 106 |
| Text of outside values, factory parameters built with no arguments | 46.5% | 684 / 110 |
| Methods builtin types lack, `next(genexp)`, builtin keywords | 45.2% | 704 / 124 |
| Environment names, methods and declared field kinds of built inputs, unpacking outside values | 45.5% | 704 / 112 |
| Wrong-kind rule narrowed, attributes builtin types lack, `open()`, `min`/`max` questions | 41.6% | 704 / 114 |
| Outside reads and pure calls, imports inside functions, asyncio combinators, helpers stopped by outside values stubbed, changed cases of earlier rounds kept | 39.4% | 788 / 114 |
| Operators, `int()` and `len()` of outside values, `super()` by C3, import-time changes by module name | 36.5% | 1,004 / 115 |
| Results that hold functions compared by what they capture, the most frequent questions first, rounds that settle nothing left behind | 31.6% | 1,127 / 115 |
| Twice a function's share of the time for its stub rounds, standard-library methods and calls given lists | 31.1% | 1,097 / 147 |
| Membership questions on sets of outside values, thread calls awaited, a module registry checked once | 30.2% | 1,081 / 147 |
| Another round for the questions an answer raises, compatibility flags, decorated functions given their inputs by position | 29.9% | 1,128 / 150 |
| HTTP status constants, `dict()` of outside values, dataclass defaults, outside text as a `str` | 29.8% | 1,099 / 150 |
| `default_factory` lambdas and standard-library factories, constant-expression defaults, `str` Enum methods, `astimezone`, inherited class methods | 29.0% | 1,163 / 150 |
| `json.dumps(default=)`, `input()`, FastMCP and MCPServer tools, `frozenset()` and outside-name defaults, set and bare container inputs | 28.2% | 1,163 / 150 |
| pydantic model fields, `with` of several items, `@contextmanager` managers made before the `with` | 27.7% | 1,163 / 150 |
| Made-up inputs of outside classes compared by questions, items written into outside values, dict lookups by outside keys, objects with attributes stored at import time | 27.2% | 1,172 / 150 |
| `id()`, `round()` and slices of outside values, `isinstance` of `Awaitable`, a lock class reached through `__import__` | 26.6% | 1,256 / 150 |
| Items stored under outside keys | 26.4% | 1,260 / 150 |
| `hasattr` of outside values a question, why a method's object is unknown, keyword attributes of outside constructors not read from the class body | 26.2% | 1,238 / 150 |
| `getattr` of outside values read as attributes, classes with `__getattr__`, `lambda *args`, numpy-index stores, `self.total += n` on class attributes | 25.4% | 1,254 / 150 |

The median run took 3.8 s instead of 4.5 s (the 90th percentile 36 s
instead of 41 s): fewer UNKNOWN cases need fewer stub rounds. Same-error
cases went from 48,976 to 58,908: an input of the wrong kind that the
code uses as an object (an `int` where it reads `.begin`) raised what
CPython raises, where it was UNKNOWN for a made-up stub that had nothing
to do with it, or for an attribute the evaluator did not know a builtin
type lacks.

What the root causes were and what was done (runs, cases):

- `name 'client' is not a local or a module constant` (13, 1,349): a
  module name bound to `None` and then, under `if URL:`, to an outside
  client, or a flag set in `try: import redis` and its `except`. Such a
  name is a value from outside now, the same in both versions while its
  binding code is.
- `method ... needs an object` (23, 1,043): `game.is_complete()` on the
  input Explore built for `game: Game`. The method runs on that input;
  one that still ends UNKNOWN is stubbed in a later round if that
  settles more cases. Its fields got numbers where the dataclass
  declares an `Enum`; they get the members now.
- A made-up stub of the wrong kind (28, 1,017): the rule counted any
  `AttributeError` on a number while any stub was used. It counts now
  only when a used stub's value has the type the error names.
- The text of an outside value (`f"{r.status_code} {url}"`, `str(row.id)`)
  and `str.get()`-style calls on builtin types (Explore's wrong-kind
  inputs) were the largest groups of the first rounds.
- Generator expressions passed to `next()` or to a call of the analyzed
  code, `enumerate(start=)`, `zip(strict=)` and `open(..., encoding=)`
  were outside the subset; `open()` and `min`/`max` of outside values
  stopped runs.

Unpacking an outside value into call arguments counted it as one item,
since a loop over an outside value runs with at most one: visualtorch's
`for a, b in zip(*np.where(adj))` raised a `ValueError` CPython does not
raise there, and 12 changed errors were shown. `zip(*v)` is an outside
value now and other such unpacking is UNKNOWN; that adds 195 UNKNOWN
cases. The five findings the builds added were checked by hand, all
real: caura's `_assemble_field` and `_serve_since` add `total_capped` to
their result, WebVideo2NAS's `get_job` adds `download_bytes` and
`download_seconds` (found once `str(row.id)` was an outside text),
creatorhub's `on_response` raises where the old version swallowed the
error (seven more inputs show it), and reflop's `embedding_bag_runtime`
reads `a["weight"]` before `a["offsets"]` now, so an input without both
raises another error.

An earlier count in the section above said 1,673 changed tests describe
their checks: that build still wrote "new test with 0 check(s)" for
helpers; the final one writes a note only for helpers that call
analyzed functions, so 1,147 of the 1,673 skipped tests have notes.

The last round (41.6% to 39.4%):

- Results that hold outside values after different outside calls (29
  runs, 1,138 cases): the log of outside calls counted reads of an
  outside value's attributes and calls of standard-library functions that
  only compute (`pathlib.Path(url).stem`, `r.status_code`); only calls
  that may change outside state count now. A coroutine or method of
  unchanged code passed outside (`create_task(ping(url))`,
  `run_in_executor(None, self._set, key)`) is the same argument in both
  versions, and a call on an attribute that holds an outside value
  (`self._cache.set`) goes outside, whatever the call graph guessed for
  `.set` (a changed `Redis.set` elsewhere made the method "changed").
- A wrong-kind error that a made-up text, a clock reading or a stubbed
  helper's value still explains runs again without those stubs; only
  numbers and `None` did.
- A constant imported inside a function (`from .timing import STRONG`)
  and `asyncio.gather`, `wait_for` and `shield` of analyzed coroutines.
- An unchanged helper that stops on an outside value it was given
  (solvent-agent's `_parse_version` running `int(seg)` on the version
  PyPI returned) is stubbed in the next round; it stopped the whole run
  before, since it might have changed what it was given.
- A later round that settles more cases replaced the earlier one whole,
  so a difference only the earlier round's sample showed was lost
  (rubbish's `moderate_topic` lost its five changed results once its
  helpers were stubbed). Those cases are kept now, which adds 83 changed
  outputs to the count.

Some cases that were the same are UNKNOWN now, and rightly: cp_measure's
`get_correlation_measurements` returns a table of the measurement
functions the commit changed, which a stub of `_dispatch` hid while the
imports inside it did not resolve; basic-memory's `_query` imports
`search_notes` in its body, which now resolves to the analyzed tool
behind `@mcp.tool(...)`, a decorator outside the subset. The finding the
round added was checked by hand: caura's `build_field` returns
`total_capped` in 25 more cases (the change already found in
`_serve_since`). Prism's `run_scan` adds `rdap` to a domain scan; the
round this build keeps shows it as a changed branch, not a changed
output.

The six rounds after that (39.4% to 29.8%):

- Operators on an outside value and plain values (`Path(root) / name`,
  `arr * 2`), `int()`, `float()` and `len()` of one give an outside
  value named by how it was made; they raised a made-up `TypeError`.
  `super()` follows the C3 order (cashews' backends with a mixin before
  the Redis class, 1,936 cases). What a module changes at import time
  belongs to that module's name: an Alembic `config.set_main_option()`
  no longer makes every module-level `config` changed.
- Results that hold functions (3,147 cases in the round before): a
  closure is compared by what it captured, and a function where the
  other version has plain data is a change. Explore tries the questions
  that hold up the most cases first and leaves a round that settles
  nothing behind instead of stopping. Those rounds used up the 60 seconds
  of a run, so 69 fewer functions were explored; a function's rounds get
  twice its share of the time left now and stop after two rounds that
  settle nothing, and the next build explored 56 more.
- `"name" in columns` with a set of outside values asks one question per
  item, `asyncio.to_thread(f, ...)` and its relatives run `f` when
  awaited, and a module-level registry (cashews' `_REGISTER = {}`) is
  checked once for both versions instead of being found unsafe the
  second time.
- An answer that moves the questions after it (solvent's `WebhookLog`,
  where `"verified" in cols` skips an `ALTER TABLE` and renumbers the
  next `execute()`) gets one more round with the new questions answered
  too. A compatibility flag set in `try: import ... except ImportError:`
  to a module constant is a question. Decorated functions get their
  inputs by position, so a wrapper reading `args[0]` no longer raises a
  made-up `IndexError`, and the coroutine a wrapper awaits runs the
  function itself instead of the decorated one again (a made-up
  `RecursionError`).
- `status.HTTP_404_NOT_FOUND` is 404, `dict(row)` of an outside row is an
  outside value, dataclass fields with a tuple default or a
  `default_factory` of the analyzed code get it, and text made from an
  outside value is a `str`: `row.device_id` on it raises CPython's
  `AttributeError`, `is None` is false, `.strip()` gives text again.
  dddpy's FastAPI routes with `responses={status.HTTP_400_BAD_REQUEST:
  ...}` (437 cases) run now.

Same-error cases went from 59,050 to 67,293, same cases from 39,091 to
47,673. The median run took 5.6 s instead of 4.0 s and the 90th
percentile 58 s instead of 34 s: the later rounds run more stub rounds
on the cases they can now settle, and these runs shared the machine
with other work, so timings vary by a few seconds between identical
builds. Functions skipped because the 60 seconds ran out went from 423
to 448 in total.

The findings the rounds added were checked by hand, and all are real but
one:

- caura's `_serve_since` returns `total_capped` in more cases (the change
  found in the round before).
- blombooru's `get_tag` returns a `rating` key; PanWatch's
  `gather_sources` returns `Evidence` objects with a `kind` where it
  returned `Source` objects, two more of them.
- basic-memory's `_format_search_markdown` writes another layout for the
  same results.
- resin's `load_weights` wraps the `JSONDecodeError` of a bad file in a
  `ValueError` now.
- Traviorel's `airport_transfer_search` rejects an airport or destination
  that starts with `-` (`ValueError: place argument must not start with
  '-'`), which the commit added against argument injection; 30 changed
  errors.
- rubbish's `moderate_topic` and `get_topic_related` return the new
  `passage` and `has_passage` fields of a topic and the new
  `content_track` and `content_genre` of a linked work.
- solvent's `RecursionError` in one commit is real: a handler registered
  with `on_event` calls the function that dispatches to it.
- The one false finding: PanWatch's `_saved_task` reads
  `row.device_id` where `row` is `db.get(Task, str(task_id))` with the
  `db` Explore made a dict, so `row` is the text default; CPython raises
  `AttributeError` in both versions, and 27 cases showed a changed
  result. Attributes a `str` lacks raise now.

The three rounds after that (29.8% to 27.7%):

- `field(default_factory=lambda: ...)` runs the lambda once per object,
  `field(default_factory=deque)` and other standard-library factories
  run, a default made of constants (`BASE + "/"`) is known, a method a
  `str` Enum defines runs (starlette-admin's `action.is_form()`, 1,272
  cases of one run), and `dt.astimezone()`, a class method inherited from
  an outside base (`Out.model_validate`) and `__import__("threading")`
  are outside values or the module.
- `json.dumps(v, default=str)` calls the default for what the encoder
  cannot write, `input()` is outside text, the tools of FastMCP 2.x and
  later and of the MCP SDK's `MCPServer` keep their function, defaults
  `frozenset()`, `tuple()` and `auth=USE_CLIENT_DEFAULT` are known, and
  parameters annotated with a set type or a bare `list` or `tuple` get
  containers.
- `Model(name=..., n=...)` of a pydantic model sets its fields when
  pydantic would keep the values unchanged and cannot fail (exact types,
  `Field` bounds met, required fields given). A `with` of several items
  runs as nested `with` statements (solvent's `with self.lock(),
  self._conn() as conn:`, both `@contextmanager` methods), and a
  `@contextmanager` function called before the `with` gives a manager
  whose generator runs there (resin's `placement = bind(...)`).

The second of these rounds made two runs of basic-memory, two of Difflet
and one of ResumeForge slower: a config loader now runs further, so
their 60 seconds ran out 77 times more and 32 fewer functions were
explored, which alone took 1,880 cases (most of them UNKNOWN) out of the
count. On the 188 runs that explored the same functions in all four
builds, the UNKNOWN share went from 28.70% to 27.87%, 27.54% and 26.92%.
Some cases that were known are UNKNOWN now, rightly: langroid's batch
helper enters `quiet_mode()`, whose generator reads a module-level
`settings` the evaluator cannot follow, where the manager was skipped
before; a pydantic configuration built with no arguments gets its
defaults in hal0, and its route runs further, into calls it cannot
follow. Same-error cases went from 67,293 to 70,598, same cases from
47,673 to 49,356; the median run took 4.7 s and the 90th percentile 47
s. The finding the rounds added was checked by hand and is real:
sloptotal's `QueueManager.queue_status` reports another expected wait
for a queue with no measured latency, since the commit gives each
endpoint a default latency (`EndpointCapacity(default_latency_ms=...)`,
30 or 10 seconds instead of 500 ms), 64 changed outputs.

The five rounds after that (27.7% to 25.4%):

- An input Explore made up for a class outside the analyzed code
  (`adj: np.ndarray`) compared with a plain value is a question, as an
  outside value is. Items written into an outside value (`profile =
  dict(row)`, then `profile["tags"] = [...]`) are kept on it, and a dict
  of the analyzed code looked up with an outside key asks `==` for each
  key in order, also when the item is stored there. An object that only
  gets attributes stored at import time (ComparIA's `settings`) is built.
- `id(x)` numbers the objects of a run (fastapi-guard's
  `_STATE_REGISTRY[(id(config), id(decorator))]`), `round()` and slices
  of outside values are outside values, `isinstance(v, Awaitable)` is
  known or a question, and `__import__("threading").Lock()` is a lock.
- `hasattr(v, "x")` of an outside value is a question with both answers,
  `getattr(v, "x")` and `getattr(v, "x", default)` read `v.x`, and an
  attribute named by an outside value is one too. A class of the analyzed
  code that defines `__getattr__` runs it for what the usual lookup does
  not find (AutoMaintainer's GitHub client proxy, alphadesk's
  `DataRouter`, 663 cases of five runs), and a lambda takes `*args` and
  `**kwargs`. Items written under a numpy index (`mask[:, -1, :] =
  False`) are kept.

The fourth round asked `hasattr` also for `getattr(v, "x", default)`,
which split cases of rubbish's `moderate_topic` and WebVideo2NAS's
`get_job` into more questions than their time allowed, and their changed
outputs (13 and 3) were lost; the fifth reads the attribute there, and
both findings are back. Checking those cases found a wrong result:
`self.total += n` where `total` is a class attribute raised a made-up
`AttributeError` in both versions, so a change in that method showed as
the same error; fixed. The fourth round also stopped reading an
attribute given as a keyword to an outside constructor from the class
body, a false default, but made it UNKNOWN also where the class body
does not have it (`self.routes` of fastapi's `APIRouter(routes=...)`);
such a name reads as an attribute the outside base gives again. On the 187 runs that explored the same
functions in all six builds, the UNKNOWN share went from 26.88% to
26.28%, 25.59%, 25.36%, 25.21% and 24.92%; same-error cases went from
55,081 to 55,698, same cases from 43,079 to 45,239, and no changed output
of an earlier round was lost in the last one.

The largest root causes left are in [BACKLOG.md](BACKLOG.md).

## Full rerun for 0.7.0: 1,767 projects, 3,491 commits

Every commit of the pilots, the 3,291 of the rerun above and the 200 of
the FastAPI and ML pilot, against its parent with `--explore`, 150 s per
run and four runs at a time. The first column is the rerun above after
its fixes, the second the build after the FastAPI and ML rounds (it ran
on all commits first), the third the build with what that run showed
missing (see the changelog: constructor parameters handed on, call
defaults kept, generators that raise a wrong-kind error about a stub).

| | Rerun above | After the FastAPI and ML rounds | With the fixes from that run |
|---|---|---|---|
| Commits run | 3,290 | 3,491 | 3,491 |
| Finished (exit code 0) | 3,244 | 3,440 | 3,450 |
| Timeouts at 150 s | 43 | 51 | 41 |
| Killed (out of memory) | 3 | 0 | 0 |
| Median / 90th percentile | 2.4 s / 31 s | 3.8 s / 43 s | 3.8 s / 42 s |
| Functions explored | 47,414 | 59,992 | 60,335 |
| Explored cases | 2,422,042 | 3,090,136 | 3,111,484 |
| UNKNOWN share | 41.4% | 29.9% | 29.5% |
| Same / same-error cases | 517,610 / 887,547 | 884,622 / 1,259,113 | 903,703 / 1,265,714 |
| Output / error changed cases | 4,719 / 2,928 | 8,825 / 4,833 | 9,110 / 4,955 |
| Runs with output or error findings | 274 | 386 | 393 |
| Runs with changes and no exploration | 641 | 423 | 413 |

On the 3,233 commits that finished in all three runs, UNKNOWN went from
41.4% to 30.2% and 29.8%, output/error changed cases from 4,716/2,928 to
7,523/4,683 and 7,805/4,805, and runs with findings from 273 to 363 and
369. By pilot, the last build leaves 29.5% UNKNOWN on the 959 commits of
the 500-repository pilot, 33.5% on the 306 of the regression suite,
30.3% on the 216 of the 110 libraries, 29.0% on the 1,810 of the
1,000-repository pilot and 23.5% on the 200 FastAPI and ML commits (new
code counted; the tables of that pilot leave it out). Runs killed for
memory in a batch of four were rerun alone: two finished, six reached
the 150 s limit (vLLM, GPTQModel, openmed, graalpython, skylos, lcm-x).

The findings each build added or lost against the one before were
checked against the code:

- Real changes the FastAPI and ML rounds found in the older pilots:
  gcsa, WeasyPrint, Byparr, PyStormTracker, Transformers4Rec,
  build123d-mcp, NanoVNA, BypassAIGC, MisakaNet, WatermarkRemover, and
  waitress's `HTTPChannel.readable`.
- Added by the last fixes, all real: lsassy's `write_credentials` and
  connexion's `example_response` (the input `self` could not be built
  before), wandb's `api_to_app_url` and `_ces_base_url` (the commit makes
  CoreWeave Forge the default server, so `api.wandb.ai` maps to
  `forge.coreweave.com/wandb`), AiSOC's `_alert_status_for_case` (the
  status table now uses the new case statuses), iPhone-use's
  `ScreenHub.frame` (adds `pause_reason`), and xiaogpt's
  `Config.__post_init__`, a regression the commit introduced:
  `self.api_base.endswith(...)` raises `AttributeError` with the default
  `api_base=None`.
- False, and fixed: tcrm's `loadTracksFromFiles`, a generator that
  raised a wrong-kind `TypeError` about a stub after its items, and rlm's
  `PrimeREPL.__init__` and `load_context`, where a `@dataclass` with its own `__init__` was
  built from its fields (`REPLResult(..., rlm_calls=...)` raised a
  made-up `TypeError`).
- Lost and right to be: Ombre-Brain's `_normalize_import_metadata` is a
  real change, but its result is now compared with an input whose
  attribute an outside call set, which the conservative rule makes
  UNKNOWN; one of vall-e's ten error changes in `TextTokenizer.__init__`
  is UNKNOWN, now that `self` keeps its default separator.
- Of little value: authlib and Blender extensions show changed errors
  only because Explore gave a number to a field the code uses as an
  object (see BACKLOG.md).

The dataclass fix came after this run, so the release build was run
again on 610 of the commits: the 310 with findings in either run and 300
others picked at random. It loses only rlm's two entries, whose 30 cases
all came from the made-up `TypeError`, and changes no other finding.
On the functions explored by both builds the UNKNOWN share goes from
27.35% to 27.29%: false same errors such as pytest's
`CallInfo.__init__() got an unexpected keyword argument 'result'` (a
dataclass with its own `__init__`) are gone, and some of those cases now
run on and stop at an unknown value. Counted over everything each build
explored in its 60 s budget the share is 27.3% and 27.4%, since the two
builds did not explore quite the same functions.

## Rerun after 0.7.0: 2,097 projects, 3,821 commits

The 3,491 commits of the full rerun for 0.7.0 and 330 commits of the
new pilot base (`research/pilot-base`, one per repository), against
their parents with `--explore`, 150 s per run, four runs at a time and
one Explore thread per run, as in the earlier reruns. The first column
is the build with the fixes for the bugs of the jarvis report (the
baseline of this round), the second the build with the narrower
comparison rules, writes into parameters, the import-time digest,
several call targets, `--patch`, secrets and YAML configuration
changes, the third the build with what that run showed missing (a dict
made up for an object, both versions rejecting a generated value, items
added to a parameter's object, item stores into what a call returned;
see the changelog).

The last build was run on 1,766 of the commits: the 1,360 partial only
for writes, the 209 with changed errors and 300 complete ones picked at
random; the others keep the second build's result. Its changes only
touch writes and cases whose two versions differ, and none of the 300
complete commits changed.

| On the 3,491 commits | Baseline | Second build | Last build |
|---|---|---|---|
| Finished (exit code 0) | 3,446 | 3,446 | 3,444 |
| Timeouts at 150 s | 36 | 37 | 39 |
| Killed (out of memory) | 9 | 8 | 8 |
| Complete | 1,224 (35.5%) | 1,231 (35.7%) | 1,248 (36.2%) |
| Median / 90th percentile | 3.7 s / 39 s | 3.7 s / 41 s | 3.7 s / 40 s |
| Functions explored | 62,388 | 63,576 | 63,609 |
| Explored cases | 3,050,112 | 3,104,812 | 3,107,203 |
| UNKNOWN share | 28.8% | 27.2% | 27.3% |
| Same / same-error cases | 921,108 / 1,226,999 | 970,018 / 1,263,382 | 970,284 / 1,263,009 |
| Output / error changed cases | 8,667 / 4,687 | 8,772 / 4,775 | 8,769 / 4,231 |
| Runs with output or error findings | 396 | 402 | 390 |

The two runs the last build timed out on took 148 and 150 s before. By
pilot, UNKNOWN went from 23.2% to 22.8% on the FastAPI and ML commits,
28.8% to 26.8% on the 500-repository pilot, 33.0% to 32.0% on the
regression suite, 29.9% to 28.9% on the 110 libraries and 28.1% to 26.6%
on the 1,000-repository pilot. On the 330 new commits, the 0.7.0 release
and the two builds leave 160, 156 and 162 complete, 25.8%, 24.3% and
24.4% UNKNOWN of about 194,000 cases, and 181, 164 and 159 changed
errors; output changes (441) and runs with findings (27) are the same.

Partial runs: of the 3,446 commits the second and last builds finished,
1,996 and 1,979 are partial for writes the flow does not follow, 1,252
and 1,235 only for them; 790 for unresolved calls by a changed name. The
second build made 28 partial commits complete and 20 complete ones
partial, 19 of them for writes such as `args.append(v)` into a
parameter's object that could not be followed back to a caller
(pdf2image, molten-nvim); the last build makes 23 commits complete, with none going
the other way. On the 561 commits whose places changed, the writes the
flow does not follow went from 93,854 places in 39,582 functions to
90,704 in 38,007; 42 of them have more places, because the flow now goes
on past a store into a new container to code that writes further.

UNKNOWN by first cause, on 353 commits both of the first two builds
finished with cases: "may be changed at import time" went from 3,623
cases to none, "the versions call different outside functions" fell by
1,178, "N possible call targets" by 787 and "the versions ask about
different outside values" by 894. Some of those cases now run on and
stop later ("results hold outside values computed from code", 832 more;
"needs an object", 597 more). The largest cause left is a callee that
stops after it receives a mutable object (about 11,800).

The findings the second build added, all checked against the code:

- Real: ChatRWKV's `run_rnn` (an `UnboundLocalError` on empty tokens
  after the new chunking loop), rssant's `_gen_urlpatterns` (a new
  `docs/daily-digest.md` route), twine's `dep_versions` and
  `list_dependencies_and_versions` (versions from `packaging`, not
  `pkginfo`), blombooru's `create_tag` (a `TagRating` entry), pip-tools'
  `filter_deprecated_pip_args` (drops `--use-pep517`) and
  `get_pip_request_failed_exception_types` (more exception types),
  werkzeug's `Response.make_conditional` (`Response(None).response` is
  now the class default `()` instead of `[]`), and proxmox-mcp-server's
  `firewall.handle`, whose new `int(args["pos"])` raises `ValueError` on
  text.
- False, and fixed in the last build: WeasyPrint's `split_first_line`
  (new code reads `style.font_config` from a dict made up for `style`)
  and tenacity's `Retrying.call` (both versions reject a made-up `int`
  field, each with its own message).

The last build loses 18 entries in 15 runs (12 of them have no finding
left), all changed errors only and all of these two kinds: tenacity, WeasyPrint, MokioMind, certbot,
so3lr, langgraph-swarm, cerberus, jinja's `auto_aiter` (`'int' object is
not iterable` in both), boltons, django-filter, qtpylib, brainrender,
langmem, datam8 and ComfyUI-DynamiCrafterWrapper. No output change is
lost.

Writes left: a debug build printed why each write a changed value
reaches is not followed, on 519 of the commits partial for writes. Item
stores into a local name the function did not make (374 places in 221
runs; a module-level dict, what a call or an attribute returned) lead,
then attributes of objects other code shares (98), items of items
(110), writes into a parameter's object whose
caller passes an object it does not own (45), global names (40),
attributes of `self` set through nested or dynamic access (72) and
parameters of functions no analyzed code calls (14). What a call
returned is followed now when the call returns a new container; the
rest is in BACKLOG.md.

Secrets and configuration: 92 secrets in 46 of the 3,821 runs (88 in
the 3,491), most of them in tests, documentation and `.env.example`
files (test fixtures, `sk-...` examples in a README), a few false
(translated UI text such as "Contraseña" in a translation file, a
`you_...` placeholder); one private key, a CA key a network simulator
ships on purpose. 2,260 configuration changes in 161 runs: environment
variables (1,342), timeouts and retries (356), resources (320), images
(139), probes (94) and replicas (9).

## Writes into module-level names and objects callees change: 747 commits

A rerun after the changes the rerun above pointed to: callees that stop
after receiving a mutable object, writes into module-level names, into
objects held by attributes, `del` of items, made-up values for inputs
the code iterates, and secrets in tests, documentation and translation
files (see the changelog). The 747 commits are the 583 partial for
writes that the debug build measured, the 140 with the most cases of a
callee that stops after receiving a mutable object (14 are in both) and
the 38 others with secrets; the baseline is the last build of the rerun
above. Same settings: 150 s per run, four runs at a time, one Explore
thread. The last build was run on the 262 commits whose write places
changed with the build before it; the others keep that build's result.

| On the 747 commits | Baseline | This build |
|---|---|---|
| Finished (exit code 0) | 747 | 747 |
| Complete | 48 (6.4%) | 60 (8.0%) |
| Median / 90th percentile | 3.9 s / 46 s | 3.6 s / 43 s |
| Functions explored | 17,087 | 17,333 |
| Explored cases | 849,635 | 858,619 |
| UNKNOWN share | 32.1% | 30.3% |
| Same / same-error cases | 256,681 / 313,773 | 271,116 / 320,540 |
| Output / error changed cases | 2,353 / 1,024 | 2,369 / 947 |
| Runs with output or error findings | 100 | 101 |
| Secrets | 92 | 74 |

Callees that stop: a function that stops before it finishes after it
was given a list, dict, set or object marks what it may have changed as
of unknown state, and its caller goes on until it reads one of them.
Measured alone on the 140 commits chosen for it, the cases of this
cause went from 99,304 to 70,747 and UNKNOWN from 39.3% to 36.5% of
about 409,000 cases; 83 runs have fewer UNKNOWN cases, 11 more by over
30 (datasette's come from functions now explored that were not
before). On the 747, the cases of this cause, by what stopped the
callee, went from about 79,300 to 58,100: an unknown branch from 48,700
to 38,800, an unknown item or attribute store from 15,700 to 8,900, an
unknown loop from 8,200 to 5,800. Some of the cases that go on stop
later: more for several call targets (+1,700) and for `issubclass` on an
outside value (+2,400 on six commits).

Writes: 12 partial runs became complete (Tkinter-Designer, DreamO,
InkTime, import-linter, idacode, pyRANSAC-3D, more-itertools, talonhub
community and four more), all for writes the flow now follows, and no
complete run became partial. The places of writes the flow does not
follow went from 42,693 in 17,560 functions to 40,113 in 16,598; 154
runs have fewer, 61 more, as the flow now goes past a module-level
name or an attribute's object into code that writes further. Following
a write by the attribute's name alone to up to 200 reads took a value
written in `CinderException.__init__` across all of cinder (from 2
write places to 960), and four runs stopped at 100,000 nodes; with the
limit kept at 20 for those, the only new run that stops there is a mypy
commit that had 1,731 places before (hydrus stopped there already).

The findings that changed, checked against the code:

- New: Orbital's `process_write` (it writes other text, real),
  Skill_Seekers' `DocToSkillConverter.__init__`, BiSeNet's
  `tools.evaluate.evaluate` and multical's `draw_board_detections`
  (different errors on made-up inputs, such as a `str` for a config
  field that BiSeNet's new code raises to a power).
- Lost: pySCENIC's `binarize` and `append_auc_mtx` (both versions got
  an `int` for a DataFrame field and failed differently; with a list
  they fail the same way), BiSeNet's `BiSeNetV2.get_params` (a stub
  item of `named_parameters()` against `named_children()`; the
  constructor's `init_weights` now stops with `self` of unknown state)
  and gcsa's `GoogleCalendar.get_events`, a real change from a list to
  a generator: a stub question new in this build (`pickle.load().valid`)
  took the case that showed it out of the 64.

Secrets: rerun on the 46 commits with any, 74 are left of 92, 57 of them
with confidence `low` (tests, documentation, examples); 10 are `high`,
among them passwords in a `docker-compose.prod.yml` and the CA key of a
network simulator. The 18 left out are translated labels (`"password":
"Contraseña"` in translation files of two Home Assistant integrations)
and placeholders (`you_...`, `not-a-secret`, `must-...`,
`local-dev-...`); DevnorsAI's `devn...` key is still found.

## Items of items, parameter objects, module names, stub rounds: 747 commits

The same 747 commits and settings as the rerun above, after the changes
it pointed to: writes into items of items and into entries of an
attribute's container, the objects a parameter gives when a caller
passes an object it does not own, functions no analyzed code calls,
module-level names read through the module, other names and
`nonlocal`, properties with a setter, a finer state after a callee
stops, `issubclass` and `isinstance` with outside classes, numbers for
inputs used in arithmetic, and stub rounds (see the changelog). The
baseline is the last build of the rerun above.

| On the 747 commits | Baseline | This build |
|---|---|---|
| Finished (exit code 0) | 747 | 746 |
| Complete | 60 (8.0%) | 83 (11.1%) |
| Median / 90th percentile | 3.6 s / 43 s | 4.5 s / 47 s |
| Analysis time | 2.9 h | 3.3 h |
| Functions explored | 17,333 | 17,371 |
| Explored cases | 858,619 | 852,609 |
| UNKNOWN share | 30.3% | 31.0% |
| Same / same-error cases | 271,116 / 320,540 | 271,672 / 309,900 |
| Output / error changed cases | 2,369 / 947 | 2,542 / 907 |
| Runs with output or error findings | 101 | 102 |
| Secrets | 74 | 74 |

The baseline's secrets are those of its separate rerun on the 46
commits with any; this build finds the same 74.

Writes: 23 partial runs became complete (pdfannots, molecule,
aiofiles, daphne, pokeapi, crawlee-python, microk8s, dcspy and 15
more), all for writes the flow now follows, and no complete run became
partial. Among those checked: reads of `self` in a class unrelated to
the writer no longer count (pdfannots, aiofiles), a property with only
a getter in another class no longer stops a write of that name
(molecule), writes into the parameters of functions no analyzed code
calls are outputs (a PLY rule of jmespath, `jwt.encode` of jose), an
entry of a dict the code makes (`self.connections[p][k]` in daphne),
and `nonlocal` names (HPI, diffrax). The places of writes the flow does
not follow went from 40,111 in 16,596 functions to 37,198 in 15,239;
193 runs have fewer, 15 more, as the flow goes on into code that writes
further (xed's `master_list[s] = True` from 2 places to 48, huey from 1
to 23).

UNKNOWN: the issubclass cases (2,557 on six commits) are gone. The
share went up from 30.3% to 31.0%, as cases now run further and stop
later: on a callee that stops at an unknown branch after receiving a
mutable object (+900), on several call targets (+700), on methods that
need an object (+400). Made-up values that both versions reject, each
in its own way, run again without stubs and are UNKNOWN rather than a
changed error (keyring's `'int' / 'str'`, about 450 cases). An input
whose constructor changed cannot be built in one version (+700).

The findings that changed, checked against the code:

- New: VM-UNet's `utils.save_imgs`, a bug the commit adds: with
  `datasets == 'retinal'`, `att_msk` is never assigned and the function
  raises `UnboundLocalError`. sabnzbd's `del_from_section` returns
  `True` for the new `indexers` section. BiSeNet's `BiSeNetV1.__init__`
  makes other layers (`aux_mode` instead of `output_aux`), gcsa's
  `Event.__init__` and `get_events` (the finding the rerun above lost,
  back), IvyeaOps' `console_session_list` (a new `running` key),
  lol-audio-unpack's two path resolvers (a lobby directory), OpenDirector's
  `adapter_for` (a new adapter), oasis' `search_tweets` (more fields),
  datam8's `set_table_tags` (a check removed), agentic-dev-team's and
  Multi-Agent's texts, and python-control's `point_to_point`, which
  takes new keywords and raised `TypeError` with them before. nltk's
  `val_dump` and Skill_Seekers' `execute_scraping_and_building` give
  other errors on made-up inputs (the code reads its inputs in another
  order).
- Lost: spectre's 58 changed errors, exrex's `sre_to_string` and
  BiSeNet's `tools.evaluate` came from made-up values of the wrong kind
  and are UNKNOWN or the same error now. detect-secrets' `_perform_scan`
  and library-skills' `_scan_context` each lost one real case (a
  warning dropped, a baseline option renamed) that left the 64 cases
  when Explore sampled others.
- python-lsp-server's `m_initialize` lost all 43 changed outputs with
  the first build of this round: a stub round that reached a deeper
  question settled 4 cases where the round before settled 5 and was
  dropped. Rounds that lead to new questions are now kept when they
  settle up to 2 of 64 cases fewer, and 39 are back.

Time: with the first build of this round five runs reached 150 s.
Following a write back to the callers that pass an attribute's or a
module-level name's object looked up the call sites of every function
in all flow links for each write; an index of argument links by
function brought the run of one commit from 27.9 s back to 9.3 s (12.5
s in the baseline) with the same result. What is left (1.16 times the
baseline for the median run, 1.12 in all) is more work rather than
slower work: the static phase takes as long as before, and the cases
that went on past `issubclass` or a callee's stop, and the wrong-kind
retries, run longer. One run (AiSOC, 116 s in the baseline) reaches 150
s.

The call graphs kept with `RD_CACHE` took about 5.8 GB for the 747
commits (1 MB for the median commit, 133 MB for the largest) and filled
the disk in the first run of this round; the runs it broke ran again.

## Full rerun with the changes since 0.7.0: 3,821 commits

All 3,821 commits of the rerun after 0.7.0, with the same settings,
after the changes of the two reruns of 747 above and those they pointed
to (a function behind a decorator from outside the analyzed code run as
written, a keyword only the new constructor takes left out of an input;
see the changelog). The baseline is the result of the rerun after 0.7.0.
Two runs ran again alone: one whose fetch failed (jmespath, the
connection was reset) and one killed for memory with four runs at a
time (cinder, 132 s alone).

| On the 3,821 commits | Baseline | This build |
|---|---|---|
| Finished (exit code 0) | 3,774 | 3,769 |
| Timeouts at 150 s | 39 | 48 |
| Killed (out of memory) | 8 | 4 |

| On the 3,769 commits both finished | Baseline | This build |
|---|---|---|
| Complete | 1,410 (37.4%) | 1,452 (38.5%) |
| Median / 90th percentile | 3.3 s / 34 s | 4.2 s / 41 s |
| Analysis time | 12.2 h | 14.2 h |
| Functions explored | 67,448 | 67,880 |
| Explored cases | 3,293,364 | 3,277,467 |
| UNKNOWN share | 27.1% | 25.7% |
| Same / same-error cases | 1,040,111 / 1,332,760 | 1,095,091 / 1,311,643 |
| Output / error changed cases | 9,165 / 4,389 | 9,724 / 4,584 |
| Runs with output or error findings | 415 | 436 |
| Secrets | 92 | 74 |

Writes: 43 partial runs became complete, all for writes the flow now
follows, and one complete run became partial (BrainCog, where the flow
goes on to 51 places in learning rules it does not follow). The places
of writes the flow does not follow went from 236,657 in 104,326
functions to 213,499 in 93,035, fewer in 1,151 runs and more in 229.
Writes are still what keeps most partial runs partial (2,062 of 2,317),
687 of them with more than 50 places.

UNKNOWN: from 973,939 cases to 926,611. Decorators from outside the
analyzed code went from 19,400 cases to 1,700 and inputs a constructor
could not take with a new keyword from 6,500 to none; callees that stop
after receiving a mutable object went from 138,000 to 114,000 cases
(at an unknown branch from 105,900 to 88,200). Cases that ran further
stop later: on several call targets (+5,600), names that are neither
locals nor module constants (+2,900), unresolved call targets (+2,500),
methods that need an object (+2,100) and `type.__init__` (+1,900).

Secrets: the 18 fewer are matches in documentation (`.md`, `.rst`),
translation files and tests (magic-python, connectlife-ha,
mopidy-spotify, AutoCVE's test fixtures), left out or kept as `low`
since the first rerun of 747; the high-confidence ones (passwords in
connection URLs of AutoCVE's compose files) are all still found.

Findings: 71 entries have output or error findings only in this build
and 28 only in the baseline. 18 and 7 of them came with the two reruns
of 747 above and were checked there; the others, checked against the
code:

- New: a bug VideoSys' commit adds: `scripts/cogvideo/sample.py` now
  calls `CogVideoConfig(world_size=1)`, and `CogVideoConfig.__init__`
  takes no `world_size`, so the script raises `TypeError`. Traviorel's
  four validators reject stations that start with `-`; gators'
  `_btf_output_columns` no longer adds the `__` columns; inflect's
  `number_to_words` groups digits another way (on made-up values
  for a stub); qikly's, haiku.rag's, ui-ux-pro-max's, daiv's and
  iPhone-use's results gain fields; dbt-score's parse error moved to
  `dbt_utils`; causal-ts' `plot` and `evaluate` (click commands, run as
  written now) check their options before reading the context, and
  kvpress' presses drop a `NotImplementedError`. Changed errors on
  made-up inputs make up most of the rest (tcrm, hypothesis, yapf,
  stardist, websocket-client, AutoSwarm, and typer's enum tutorial,
  given a number for its enum).
- Wrong: prometheus-async's `start_http_server` (36 changed outputs)
  moves from `@asyncio.coroutine` with `yield from` to `async def`: run
  as written, the old version gave its generator object. A generator
  function behind such a decorator stays unknown now (36 to none).
- Lost: Sniffles' `unpack_phase` (48 changed outputs, `(0, 0)` to
  `(0, '.')` for a number): Explore gave the input only lists, as the
  code unpacks it, though it catches the `TypeError` a number raises.
  An unpacking in a `try` that catches `TypeError` no longer narrows the
  input to lists (48 again). The other lost ones came from made-up
  values that run another way or are UNKNOWN now (bottle, HAP-python,
  AFC-Klipper, virtualenv, AutoSwarm) or left the 64 sampled cases
  (flights, ChatRWKV, vision-agent, streaming, boltons, werkzeug).

Time: 1.27 times the baseline for the median run and 1.16 in all, the
same in each part of the run, close to the 1.16 and 1.12 of the second
rerun of 747. Nine more runs reach 150 s: five that took 127 to 145 s in
the baseline and four the baseline lost for memory. The runs `timeout` stopped had left their copies of the
commits in `/tmp` (2,305 by then, about 40 GB): a run stopped by a
signal now removes them.

## Full rerun after 0.8.0: 3,821 commits

All 3,821 commits again, with the same settings, after the precision
check below and this round's changes (the changelog's "Unreleased"):
the confidence of a finding and the fixes the hand check pointed to,
the kinds of writes the flow does not follow, new containers made in a
call's argument, methods of the analyzed code run on made-up inputs,
analyses shared per snapshot, gzipped call graphs and the cleanup of
runs killed outright. The baseline is the full rerun with the changes
since 0.7.0 above. With four runs at a time, 12 were killed for memory;
they ran again alone, at 4.0 to 7.7 GB each at their peak: 4 finished
and 8 reached 150 s (in the baseline 7 of them had reached 150 s, 3
were killed and cinder's 2 had finished). The two builds take the same
memory: cinder's `b99437f1` peaked at 3,966 MB with the baseline's
build and 3,987 MB with this one, and 1Cat-vLLM's `442196d6` at 7,278
MB and 7,296 MB when it reached 150 s.

| On the 3,821 commits | Baseline | This build |
|---|---|---|
| Finished (exit code 0) | 3,769 | 3,774 |
| Timeouts at 150 s | 48 | 47 |
| Killed (out of memory) | 4 | 0 |

| On the 3,769 commits both finished | Baseline | This build |
|---|---|---|
| Complete | 1,452 (38.5%) | 1,452 (38.5%) |
| Median / 90th percentile | 4.2 s / 41 s | 3.2 s / 34 s |
| Analysis time | 14.2 h | 12.4 h |
| Functions explored | 67,880 | 68,375 |
| Explored cases | 3,277,467 | 3,303,406 |
| UNKNOWN share | 25.7% | 25.1% |
| Same / same-error cases | 1,095,091 / 1,311,643 | 1,105,787 / 1,339,941 |
| Output / error changed cases | 9,724 / 4,584 | 9,594 / 4,578 |
| Runs with output or error findings | 436 | 434 |
| Secrets | 74 | 74 |

Writes: no run changed between complete and partial. The places of
writes the flow does not follow went from 213,499 in 93,035 functions to
213,348 in 92,940, fewer in 114 runs and more in 16: new containers made
in an argument (`f({"k": v})`, `f(dict(extra))`) are the callee's own,
but few runs were partial for those alone. The partial reason now says
why the flow stops at each place; over the 2,064 runs with such places:

| Kind of place | Places | Runs |
|---|---:|---:|
| Attributes read through many other objects | 58,445 | 1,068 |
| Objects the code got from elsewhere | 49,498 | 1,558 |
| Attributes where code reads attributes by computed name | 30,515 | 164 |
| Objects attributes hold that other code may hold too | 29,526 | 1,271 |
| A parameter's object a caller got from elsewhere | 16,234 | 897 |
| What a call returned | 15,478 | 993 |
| Module-level names read in ways the flow does not see | 5,505 | 732 |
| Attributes also read outside functions | 4,515 | 468 |
| Attributes of classes with attribute hooks | 4,011 | 111 |
| Dunder attributes, properties, names of an enclosing function | 1,477 | 380 |

On the 300 runs partial for writes with the most places (21,800), the
first three kinds were 70% of the places; 31 of the 199 runs partial
only for writes had a single place left, of many kinds (a loop variable
over the function's own list, the result of a project function that
returns a new container, a `DataFrame`, a `.json()` result).

UNKNOWN: from 841,800 cases to 829,300. Methods that need an object, as
the first cause of a case, went from 14,800 cases in 316 runs to 5,500
in 99 (from about 24,200 to 8,300 counting every cause): a method the call
graph gives as the one target of a call on a made-up input
(`packer.make_can_msg(...)`, `self.request_validator.validate_...`) runs
on it, except a placeholder whose body only raises or passes. On six
picked runs this took PyBoy from 2,624 UNKNOWN cases to 2,553, waitress
from 524 to 454, Bottles from 948 to 813 and opendbc from 239 to 149;
without the placeholder rule oauthlib gained 266 changed errors from
`NotImplementedError` stubs no real caller reaches. The other causes
stay where they were: results not comparable by a rule (72,200 cases),
callees that stop at a branch on an unknown value (56,700), several call
targets (22,000), unresolved call targets (10,600).

Findings: 21 functions have output or error findings only in this build
and 16 only in the baseline, checked against the code:

- Lost: six were labelled wrong in the hand check below and are fixed
  (reolink-fw-archive's `dict | dict`, pip-compile-multi, sqlparse,
  mopidy-spotify, genpac, JobSpy's packed arguments), ramalama's was the
  same `dict | dict` mistake, and prometheus-async's generator behind
  `@asyncio.coroutine` is UNKNOWN as intended. claude-video's `is_url`
  and websocket-client's `connect` rested on a made-up `urlparse`,
  computed now. BiSeNet's and rlm's constructors were findings only
  through `**kwargs`, which held a renamed parameter's old name: what
  they leave in `self` was never compared, so their real change went
  unseen (the comparison of `self` below finds both again). Four real
  ones went: stocking-texture-tool's `export` (labelled real; its cases
  left the 64 sampled), python-lsp-server's `m_initialize` (UNKNOWN now
  at a question about `bool(unquote(...))`), and two functions that
  split URLs and were given none with a scheme once `urlparse` was
  computed: nemorosa's `parse_libtc_url`, which adds a `path` field, and
  watermarks-remover's `rewrite`, which checks its base URL first.
- New: real changes with high confidence in Sniffles' `unpack_phase`
  (`(0, 0)` to `(0, '.')`, back since the hand check), gemini-skills'
  `normalize_file_uri`, codex-autoresearch's `status`, sabnzbd's
  `get_base_url` and wandb's `_parse_remote_url` and `_authorize_url`;
  fields added in ui-ux-pro-max and wagtail-personalisation (medium);
  the rest are changed errors on made-up inputs, rated low. Four of
  those, in claude-obsidian (40 cases), were wrong: `os.O_DIRECTORY` and
  `errno.ELOOP` had no model and were taken for classes, so
  `os.O_RDONLY | os.O_DIRECTORY` raised `TypeError: unsupported operand
  type(s) for |: 'int' and 'type'` in the old version.

Fixes followed (changelog). The `os.O_*` flags and `errno` codes have
their Linux values and a constant-style name without a model is a value
from outside; code that splits URLs is given the URLs of its docstrings
or a plain `https://` URL. Run on the 32 commits above and 200 others
picked at random, that build drops claude-obsidian's 40 wrong changed
errors (UNKNOWN now: a `PurePosixPath`'s `parts` is still outside) and
finds nemorosa's `path` again in 8 cases, with no other function gaining
or losing findings; the UNKNOWN share of the 230 runs went from 24.4% to
24.6%, claude-obsidian's cases for most of it.

Then what a method or `__init__` leaves in `self`, and in any object of
the analyzed code it is given, is compared as dicts, lists and sets
were. On the same commits (229 finished by both builds), 17 functions in
9 runs gained findings and none lost any; output-changed cases went
from 818 to 1,535, runs with findings from 37 to 45, the UNKNOWN share
stayed at 24.8% and the time at 1.01 times. All 17 were checked against
the code; all leave a different state for the inputs shown:

- Attributes removed or renamed: oauthlib's six endpoint servers no
  longer set `enable_jsonp` (the commit removes JSONP support), virtme-ng's
  `VirtioFSConfig` moves `guest_tools_path` and `memory` to a new class,
  JobSpy's three scrapers set `proxies` instead of `proxy`, BiSeNet's
  two models `aux_mode` instead of `output_aux` (the findings lost above).
- Values changed: aegra's `WorkerExecutor` keeps its job tasks in a dict
  instead of a set, onionshare's settings offer Arabic and Swedish,
  pip-compile-multi's controller lists a new feature in another order,
  and wandb's `_update_system_settings` clears the base URL it used to
  set for `https://api.forge.coreweave.com`, now the default host.
- rlm's `PrimeREPL` keeps different `**kwargs`: Explore gives the
  parameters of both versions, and a renamed one lands in the other
  version's `**kwargs`. Real for those arguments, though no caller passes
  both names.

The first runs of the comparison found three mistakes, fixed before the
numbers above: an attribute only read from an object Explore made up for
an input counted as left in it (Byparr's `dep.page`, wandb's
`_global_path`, vllm-rlt's cache manager); an object that keeps its owner
(`AddHashes(self)`) was compared as a whole 32 levels down, where an
attribute only the new version sets counted (pip-compile-multi showed
five feature objects for one changed list); and the copy of `self` kept
for methods read state that a stopped `__init__` had left unknown, which
made 480 of finathink's cases UNKNOWN. ui-ux-pro-max's `generate` lost
its 5 changed cases in one run of the build with the comparison and kept
them in the next: which stub answers Explore tries depends on the cases
before them.

Time: 0.76 times the baseline for the median run and 0.87 in all (0.80
for runs under 30 s, 0.91 for the 523 longer ones): the analysis of
which objects a callee may change and the names each module binds are
worked out once per snapshot. With no Explore time limit
(`--explore-seconds 0`) the results are identical to those of a build
without the sharing; pre-commit's commit took 32.6 s instead of 40.4 s,
diskcache's 28 s instead of 40 s, and LiteReality's 36 s where it had
reached the 60 s Explore limit. Four runs that reached 150 s in the
baseline finish (SkillEvaluator 138 s, agent-foundation 149 s,
experiential 145 s, PraisonAI 116 s), none the other way.

## Full rerun for 0.9.0: 3,821 commits

All 3,821 commits again, with the same settings, after this round's
changes (the changelog's 0.9.0 up to the fixes this rerun led
to): a case can call what the entry returned (`then_call`), questions
about an outside value are asked as families, the flow follows writes
through objects of a known class and containers that stay the
function's own, Explore keeps one order and stops a round early when
every case ends UNKNOWN for one reason, and the memory and speed work.
The baseline is the full rerun after 0.8.0 above. With four runs at a
time, 5 were killed for memory, all of which had reached 150 s in the
baseline; run again alone, all five reach 150 s again (skylos at a
peak of 5.0 GB, the two lcm-x commits at 3.8 and 3.9 GB).

| On the 3,821 commits | Baseline | This build |
|---|---|---|
| Finished (exit code 0) | 3,774 | 3,772 |
| Timeouts at 150 s | 47 | 42 |
| Killed (out of memory) | 0 | 5 |

| On the 3,768 commits both finished | Baseline | This build |
|---|---|---|
| Complete | 1,452 (38.5%) | 1,467 (38.9%) |
| Median / 90th percentile | 3.2 s / 34 s | 2.9 s / 28 s |
| Analysis time | 12.5 h | 10.8 h |
| Functions explored | 68,246 | 69,211 |
| Explored cases | 3,297,511 | 3,259,686 |
| UNKNOWN share | 25.1% | 23.4% |
| Same / same-error cases | 1,102,673 / 1,338,031 | 1,117,898 / 1,340,795 |
| Output / error changed cases | 9,459 / 4,578 | 15,280 / 4,792 |
| Runs with output or error findings | 432 | 548 |
| Runs Explore did not run in | 419 | 382 |
| Secrets | 74 | 74 |

Writes: the places of writes the flow does not follow went from 214,024
in 93,095 functions to 206,158 in 90,207, fewer in 740 runs and more in
84; 15 runs became complete and none partial. A partial report now says
how much of the changed flow it follows (`completeness.flow`).

UNKNOWN: from 829,500 cases to 764,800. By first cause:

| First cause | Baseline | This build |
|---|---:|---:|
| Results not comparable by a rule (returned functions among them) | 72,220 | 64,244 |
| Callees that stop at a branch on an unknown value | 56,738 | 51,792 |
| Several call targets | 22,024 | 19,970 |
| Unresolved call targets | 10,562 | 8,885 |
| Methods that need an object | 5,462 | 4,375 |
| Step budget | 4,332 | 4,544 |

Findings: 218 functions have output or error findings only in this
build (127 rated high, 79 medium, 12 low) and 13 only in the baseline;
another 201 gained and 52 lost only branch changes. Most of the new ones
come from comparing what a method leaves in `self` (130 functions),
which the last rerun tried on 232 commits only. All were checked against
the code:

- Lost (13 functions): four had been found only on made-up values of
  the wrong kind (claude-obsidian's three approval checks, typer's
  `tutorial002`), and pyelftools' two `get_top_DIE` only on what two
  values that print alike held, a made-up `{}` and an `OrderedDict()`.
  dm-haiku's `wrapped_init_fn` is found through the function that
  returns it. dbt-score's `lint`, IvyeaOps' `console_session_list` and
  MonkeyOCR's `choose_example` are found again after the fixes below.
  ui-ux-pro-max-skill's `generate_design_system` (three copies) stays
  UNKNOWN at an equality of two fields of the same CSV rows (BACKLOG).
  Of the 52 functions that lost only branch changes, PasteMD's dialogs
  are found again after the fixes below, and Princess-connection-farm's
  six `goto_*` had been branch changes only because the baseline built
  more objects at import (BACKLOG).
- New, an attribute one version does not set (59 functions): 46 real
  (an attribute removed, renamed in public, or moved to another object:
  oauthlib's `enable_jsonp`, django-filter's `order_by`, pysat's
  `conf_limit` to `confl_limit`, Gooey's `option_stings` typo fixed). 13
  were not changes of the object: the new class or its base gives the
  attribute as a property, a method or a class attribute (tenacity's
  `stop`, gunicorn's `headers`, ParallelSSH's `hosts` in a base class
  of another module, dwave's `embedding`), a private attribute renamed
  with the same value (urllib3, seaborn, PyDMD, artifacts,
  micropython-mqtt, a `_provider_sems` to `_brakes`), and deptry's
  dataclass field renamed, which made the `self` Explore gave the
  method differ before it ran.
- New, other findings (159 functions, of which 158 checked; the other
  is not in the analysis under the name the comparison lists): 146
  real (rerankers' provider `isaacus` added, faugus-launcher's
  `runtime` key, open-parse's new `CombineSlicedImages` step,
  spectre's `groupby` prefixed with `date,`, supermimic's state size 51
  to 49). 2 are a change of type alone: flask-restx's `marshal_with`
  defaults to `HTTPStatus.OK` instead of `200`, which counts as `1` and
  `1.0` do. 6 rest on made-up values of the wrong kind and are rated
  low (cashews, spleeter, insights, DeeZy, django-extensions' two,
  whose old version also failed to read a name its enclosing function
  imports, fixed below). 4 were false: artifacts' validator holds a
  registry whose private attribute was renamed (fixed below);
  Autovisor's input is built from a test double the commit changed;
  DreamO now passes an outside constructor its own defaults; and
  Semantic-VAE replaced an outside function with a local copy, whose
  result differs from the made-up one (BACKLOG).

Time: 0.86 times the baseline in all (10.8 h against 12.5 h on the
commits both finished) and 0.91 for the median run. Four commits that
reached 150 s in the baseline finish (WyckoffTradingAgent, AiSOC,
javis-os and passivbot, at 138 to 145 s); four reached it only in this
build: gaia's and agent-foundation's had taken 149 s, and BlackSheep's
and Memento-Skills' 22 s and 45 s. Those two compared objects that
refer to each other along every path (fixed below).

The fixes (the last items of the changelog's 0.9.0): what the new
class or a base in another module gives as a property, a method or a
class attribute is no attribute "not set"; a private attribute renamed
with the same value is no change of its object, nor of one that holds
it; an input each version makes differently before a method runs is
compared only on what the method changes; objects that refer to each
other are compared once per pair; a function defined inside another
reads the names its enclosing function imports. Explore tries first the
literals only one version compares with, gives a `Callable` parameter
of a constructor a function from outside, and goes on from a round left
behind once the best round has nothing left to try.

They were run on 575 of the commits: the 232 of the earlier sample and
343 whose findings of any kind changed in the full rerun, that reached
150 s, or in which Explore newly left constructors out (the five killed
left out). What this run gained and lost was checked against the code,
and led to two more fixes, run again on the commits they concern (169
commits with unknown cases the first rule can settle, 8 that iterate an
object of the analyzed code):

- A branch added before a `raise` the input alone decides is a branch
  and error change: Qwen-MM-Plugins' new `backend == "serply"` calls
  `requests.get` where the old version raises `ValueError`. The rule
  for different outside calls this round added had made four such
  functions UNKNOWN, as only one version went past a value from
  outside. The rule found 16 more functions, 13 of them changes of the
  commit (the other three are below): oauthlib's
  `prepare_token_revocation_request` raises `TypeError` for a
  `callback` now, gemini-skills' `upload_file` raises without
  `GEMINI_API_KEY`, rerankers and Windows-Use accept a new provider,
  waitress' `HTTPChannel.service` raises `IndexError` for an empty
  list of requests, and Semantic-VAE's copied `AudioPathDataset`
  misses its `import glob`, a real `NameError`.
- A `for`, `list()` or unpacking of an object of the analyzed code goes
  through its `__iter__`; it raised a made-up `TypeError`. The rule
  above made it an error change in werkzeug's `get_wsgi_headers`; it is
  an output change now (the new version leaves `self.response` empty).

| On the 533 commits every run finished | Full rerun | With the fixes |
|---|---|---|
| UNKNOWN share | 23.4% | 23.1% |
| Output / error changed cases | 8,529 / 1,146 | 8,413 / 1,342 |
| Runs with output or error findings | 218 | 221 |
| Complete | 147 | 147 |
| Median / 90th percentile | 5.5 s / 42 s | 7.4 s / 60 s |
| Analysis time | 2.2 h | 2.9 h |

Findings, against the full rerun (on the 529 commits both finished):
19 functions lost output or error findings and 33 gained them, and all
were checked against the code.

- Lost: 17 are the false findings the fixes are for (tenacity,
  gunicorn, ParallelSSH's two, urllib3, seaborn, PyDMD, artifacts' two,
  micropython-mqtt's `_publishTimeout`, dwave, deptry's two,
  django-extensions' two, the internship list's `HostLimiter`, and
  werkzeug's `freeze`, whose `content_length` is a property of a base
  class in another module). stocking-texture-tool's `export` is a
  branch change only in the cases sampled (see "Precision of
  findings"), and nltk's `val_dump` lost a low error change made of a
  made-up value. The others the sample lost came back with the fixes or
  in a second run (codex-autoresearch's `status` and ui-ux-pro-max's
  two `generate`, cut by the time limit in the first).
- Gained: 27 are real. dbt-score's `lint`, IvyeaOps'
  `console_session_list` and MonkeyOCR's `choose_example` were found
  again (above); python-lsp-server's `m_initialize` adds
  `foldingRangeProvider`, reolink-fw-archive's `add_and_clean` adds
  `model_id` and `hw_ver_id` to live firmware, werkzeug's
  `get_wsgi_headers` clears the body for a status without one,
  findatapy's `download_daily` was a stub returning `None` and now
  downloads, pypykatz's `asreproast` now calls itself where it meant
  the imported function and fails, and shortlist's `whats_new_seen`
  accepts the version the commit bumps to. 6 rest on made-up values:
  of the wrong kind (spleeter, connectlife-ha, django-cms'
  `validate_path` given a list), an answer no supported Python gives
  (yapf's `FormatFiles` with `sys.version_info[1] < 6` true), an input
  without a key its only producer always sets (RedditVideoMakerBot's
  `imagemaker`), and a copied outside function (Semantic-VAE's
  `AudioLoader`, BACKLOG). None is false.

The sample's time grew with the load: it ran three commits at a time
beside another run. Run alone, the three commits whose time grew most
in it (1.6 to 2.1 times: conan, resin, pyelftools) take 70 s, 48 s and
26 s with this build, 76 s, 48 s and 26 s with the build before the
last fixes, and took 64 s, 53 s and 25 s in the full rerun.

## Final rerun for 0.9.0: 3,821 commits

All 3,821 commits with the code of 0.9.0, against the results of 0.8.0
("Full rerun with the changes since 0.7.0" above). The settings are the
same (four commits at a time, one Explore thread, 60 s and 100 functions
for Explore) but for the limit of one run: 600 s, where the reruns before
it had 150 s.

| On the 3,821 commits | 0.8.0 | 0.9.0 |
|---|---|---|
| Finished (exit code 0) | 3,769 | 3,813 |
| ... of them within 150 s | 3,769 | 3,719 |
| Reached the limit | 48 (150 s) | 2 (600 s) |
| Killed (out of memory) | 4 | 4 |
| Not on GitHub any more | 0 | 2 |

| On the 3,767 commits both finished | 0.8.0 | 0.9.0 |
|---|---|---|
| Complete | 1,450 (38.5%) | 2,824 (75.0%) |
| UNKNOWN share | 25.5% | 6.6% |
| UNKNOWN cases | 841,574 | 384,820 |
| Functions explored | 67,861 | 140,840 |
| Explored cases | 3,304,157 | 5,852,178 |
| Same / same-error cases | 1,094,682 / 1,311,479 | 2,263,112 / 2,607,614 |
| Output / error changed cases | 9,724 / 4,584 | 45,416 / 12,818 |
| `outside_changed` cases | - | 448,112 |
| Functions with output or error findings | 773 | 3,112 |
| Runs with output or error findings | 436 | 1,085 |
| Runs Explore did not run in | 421 | 325 |
| Runs with functions beyond Explore's budget | 211 | 1,158 |
| Median / 90th percentile | 4.2 s / 41 s | 10.4 s / 79 s |
| Analysis time | 14.2 h | 29.9 h |

On the 40,925 functions that both versions explored, 27.4% of the cases
were UNKNOWN and 5.5% are.

How to read this:

- Part of what was UNKNOWN has a name now rather than an answer:
  `outside_changed` says that the versions use code outside the
  repository differently, and how. It is 7.7% of the cases, and all that
  22,553 functions show.
- 1,429 reports became complete and 55 partial. Those 55 were complete
  only because the flow missed what they now name. 0.8.0 missed callers
  and flows in other reports it called complete too (CHANGELOG).
- The time goes to a longer flow: it follows writes into attributes,
  items and module-level names, so more functions are in scope. In 1,158
  runs some of them are beyond Explore's budget (100 functions, 60 s) and
  are listed as not run. The nearest to the change run first.
- 45% of the cases (40% before) fail with the same error in both
  versions, and for 27,584 functions, a fifth as before, every case does.
  They say that this error did not change, and little else.

Findings: 678 of the 773 functions 0.8.0 had findings for still have
them. 41 are `outside_changed` and 9 a branch change now, 11 have UNKNOWN
cases, 11 were not run (the budget, or run through other functions), and
23 show no difference. These 23 were compared with the commits: 14 are
real changes that no case reaches now (hypothesis' `from_dtype` refuses a
dtype class, Bert-VITS2's `get_emo` calls itself with an argument
missing, paramiko's `sign_ssh_data` has no hash for an `ssh-rsa`
certificate), 8 had rested on made-up values of the wrong kind and one
was false (`dict | dict` raised a `TypeError` in 0.8.0). The cases left
are the same in both versions, but the report does not say that none of
them runs the changed line (BACKLOG, "From the final rerun for 0.9.0").

2,508 functions have findings only in 0.9.0. They were not all checked by
hand, as they were in the reruns before. In a random sample of 22, 19
follow from lines the commit changed, 2 rest on made-up values of the
wrong kind, and one was not traced to a line. Of the 3,147 functions with
findings in all runs, 704 have a case of high confidence, 1,792 of medium
and 651 only of low.

What did not finish: two ludwig commits (over 600 s), two of 1Cat-vLLM,
one of modelscope and one of mlx-vlm (over 13 GB of memory). None of the
six finished in 0.8.0. noharm-ai/backend (two commits) is gone from
GitHub. 14 runs were killed for memory beside others and run again alone:
11 finished (peaks of 2.3 to 10 GB), modelscope and two of quimb did not.

What the run led to: the two quimb commits, which 0.8.0 finished, needed
over 13 GB for one `itertools.product(range(d), repeat=n)`. They were
run again with the fix (3 GB); the other results are from the build
before it. On 16 commits with enough time for both builds, the two give
the same results in all but two functions, whose number of cases also
varies between runs of one build.

### 200 commits no run had used

The rules were tuned on the commits above, so 200 other ones were run
once with the release build: one commit each of 200 repositories drawn at
random from those in [`research/pilot-base`](../research/pilot-base/README.md)
that no run or sample had used (four runs side by side, 600 s). They are compared
with the 330 commits of the same search in the run above, because those
projects are smaller than the ones of the first pilots.

| | 330 used before | 200 new |
|---|---:|---:|
| Finished | 330 | 198 |
| Complete reports | 87.3% | 83.3% |
| UNKNOWN cases | 5.5% | 3.9% |
| Functions run | 7,676 | 5,370 |
| ... with findings | 176 (2.3%) | 162 (3.0%) |
| Runs with findings | 75 (23%) | 56 (28%) |
| Median time | 3.3 s | 5.1 s |
| 90% within | 52 s | 67 s |

The new commits do not do worse beyond what 200 commits can tell apart.
The findings were not checked by hand. Two runs were killed for memory
beside the others; alone, both finish: TensorRT-Model-Connect (54 MB of
Python) in 376 s with 10.8 GB, mixle (32 MB) in 241 s with
8.3 GB.

## Precision of findings: 120 findings checked by hand

How many of the cases whose output or error changed are real changes of
the commit? 120 of the 773 functions with such cases in the full rerun
above were checked by hand against both versions of the source: 120 runs
picked at random among the 436 with findings, one function at random in
each, and its first two changed cases. The labels, with a note and the
line of the change for each, are in `research/findings-check/labels.tsv`;
`research/findings-check/precision.py` measures a build against them.

| Label | Meaning | Count |
|---|---|---:|
| Real | The commit changes what the function returns or raises for inputs real callers can pass | 88 |
| Bug | As real, and the new behaviour is a bug the commit adds | 2 |
| Artifact | The versions differ only for made-up values real callers do not pass | 21 |
| Wrong | The simulation differs from CPython; run, the versions behave the same | 9 |

The two bugs: einops' commit adds a parameter to
`_reconstruct_from_shape_uncached` that the TensorFlow layer does not
pass, so `_compute_output_shape` raises `TypeError` for every input, and
algotrading's `Binance.sell` leaves `prec_quantity` unassigned when given
a quantity. The artifacts come from inputs of the wrong kind (a list for
the text vaderSentiment scores, a string where a tensor has an int shape
in ACE-Step and open_clip, `may_upgrade = 0` on a gunicorn request),
results of outside calls no real call gives (numpy returning a scalar in
eht-imaging, a negative request lookahead in waitress) and objects used
out of order (`__exit__` without `__enter__` in solara).

The nine wrong ones and one artifact, and what this round changes for each:

- reolink-fw-archive: `dict | dict` raised a made-up `TypeError` (fixed
  in 0.8.0).
- gcsa: `raise NotImplemented` was reported as a `NotImplemented`
  exception; CPython raises `TypeError` (fixed in 0.8.0; the change to
  `NotImplementedError` it shows now is real).
- pip-compile-multi: a class attribute was read from the first class of
  the MRO that has one in its body, not the nearest binder
  (`UseCache.CLICK_OPTION` hidden by `BaseFeature.CLICK_OPTION = None`).
- sqlparse: `@unicode_compatible`, defined as `return cls` under
  `if PY3:`, made the class opaque; such class decorators, and
  `python_2_unicode_compatible` of six, Django and future, are identity
  now.
- mopidy-spotify: a `match` class pattern on an outside value ignored the
  `isinstance` answers the case gave; it asks the same question now.
- genpac: Python 2's `except Exception, e:` was read as a tuple of
  exception types, and `e` was unbound; such a clause is UNKNOWN now.
- JobSpy: `**kwargs` passed on with another key (`proxy` to `proxies`)
  counted as an argument left changed; packed arguments are no longer
  compared as arguments.
- wandb (labelled an artifact): the case stubbed
  `urlsplit(url).hostname`, and the stub contradicted the URL. The four
  `urllib.parse` functions are computed now, and the finding is real:
  `https://api.wandb.ai` now leads to `https://forge.coreweave.com/wandb`.
- Left: PocketFlow's `get_mdc_description` stubs answers about a
  `pathlib.Path` of known text that contradict it (BACKLOG), and
  authlib's `set_request_authentication`, where the stubs' answers and
  the made-up inputs reach `NotImplementedError` only in the new version
  (low confidence).

The rules for `confidence` (SIMULATION.md, "Confidence of a finding")
come from these labels. A function counts by the best confidence of its
changed cases:

| Confidence | Findings as the rerun reported them | Real | This build | Real |
|---|---:|---:|---:|---:|
| high | 33 | 33 (100%) | 32 | 32 (100%) |
| medium | 56 | 45 (80%) | 54 | 46 (85%) |
| low | 31 | 12 (39%) | 28 | 14 (50%) |
| All | 120 | 90 (75%) | 114 | 92 (81%) |

With this build all 90 real findings stay; 6 of the 9 wrong ones and
none of the 21 artifacts go away (`precision.py` on the run of the 120
commits: real 88 kept, bug 2, artifact 21, wrong 3 kept and 6 gone). The
columns for this build count wandb's and gcsa's findings as real, as
their cases are now. 13 of the 20 artifacts left are low, 7 medium. An
earlier build also made a case UNKNOWN when both versions raise
different errors and one went past an unknown value: it lost 11 real
findings (dm-haiku's `NonEmptyStateError`, lean-explore's `typer.Exit`)
and 9 artifacts, and was left out.

The build for 0.9.0 (`precision.py` on the run of the 120 commits: real
87 kept and 1 gone, bug 2, artifact 21, wrong 4 kept and 5 gone) keeps 89
of the 90 real findings. stocking-texture-tool's `export` is a branch
change only: in the cases this build samples, the old version rejects
`kind='texture'` and the new one goes on and raises `ValueError` for a
folder the made-up `os.path.isdir` says is missing, and an error change is
told by the exception type, not the message. The case where
`os.path.isdir` is true and the new version reached a `TypeError` was not
sampled (it went the same way once after 0.8.0 and came back).
reolink-fw-archive's `add_and_clean`, labelled wrong for the `dict | dict`
fixed in 0.8.0, has another finding now, and it is real: given
`source='live'` and an info without `sha256`, the new version adds
`model_id` and `hw_ver_id` to the firmware (high). Counting it, wandb's
and gcsa's as real:

| Confidence | Findings | Real |
|---|---:|---:|
| high | 34 | 34 (100%) |
| medium | 55 | 47 (85%) |
| low | 25 | 11 (44%) |
| All | 114 | 92 (81%) |

The wrong findings left are PocketFlow's and authlib's (above); of the 20
artifacts, 13 are low and 7 medium, as before.
