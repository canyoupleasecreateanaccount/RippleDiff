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
