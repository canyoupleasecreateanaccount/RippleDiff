# TODO for the next version (0.9.0)

What the next release needs, so that nothing is forgotten. The problems
behind each item, with numbers and examples, are in
[docs/BACKLOG.md](docs/BACKLOG.md) ("From the full rerun after 0.8.0");
the release steps are in [docs/RELEASING.md](docs/RELEASING.md).

## Before the release

- [x] Once 0.8.0 is merged and tagged (PR #16): merge `main` into the
      working branch, so that the pull request for 0.9.0 shows only the
      changes since 0.8.0 (11d02e1).
- [x] Full rerun of the final build on all 3,821 pilot commits, against
      the full rerun after 0.8.0 (PILOT.md). The comparison of what a
      method leaves in `self` was only run on 232 commits: there it took
      output-changed cases from 818 to 1,535. Done (PILOT.md, "Full rerun
      for 0.9.0"): UNKNOWN 25.1% to 23.4%, complete 38.5% to 38.9%,
      output-changed cases 9,459 to 15,280, 0.86 times the time; the
      fixes it led to were run again on a sample of 575 commits.
- [x] Check by hand a random sample of the findings that come from
      comparing `self` and other objects (a new kind of finding), and run
      `research/findings-check/precision.py` on the 120 labelled commits:
      all 90 real findings must stay. The 17 functions with new `self`
      findings on the 232-commit sample were all real. Of the 90 real
      findings 87 stay on that build: dm-haiku's `wrapped_init_fn` is now
      explored through the function that returns it (precision.py looks
      it up there), inflect's `number_to_words` came back with the
      annotation fixes, and dbt-score's `cli.lint` (low, an error class
      that changes) is lost: `Config.load` runs further and stops at a
      longer chain of questions about `tomllib.load()`. The build for
      0.9.0 keeps 89: dbt-score's `lint` is found again, and
      stocking-texture-tool's `export` is a branch change only in the
      cases it samples (PILOT.md).
- [x] Check every function that gains or loses findings in the full
      rerun against the code, as for 0.8.0. 218 gained and 13 lost
      output or error findings: 192 gained are real, the false ones that
      a rule tells apart are fixed, the rest are in BACKLOG ("From the
      full rerun for 0.9.0").
- [x] Numbers in the changelog's 0.9.0 section, README status and
      numbers, coverage (85.3% of lines, 91% of functions).
- [x] Release steps of RELEASING.md: version `0.9.0` in `Cargo.toml`, the
      lockfiles (`cargo build`, `cd wasm && cargo update -p ripplediff`),
      `scripts/build-report-assets.sh`, changelog heading `## 0.9.0`, the
      pinned version in `examples/ci/`.
- [x] Schema 0.8 (`confidence`, `confidence_reason`, `difference`): say
      in the changelog that consumers of `analysis.json` get new fields.
- [ ] The RippleDiff page on the website: the confidence of findings;
      the pilot numbers ("14 open-source projects" is old); generators
      and async are no longer always UNKNOWN.

## Work for 0.9.0

From the full rerun after 0.8.0, largest first:

- [x] Writes the flow does not follow (21,800 places on the 300 commits
      with the most): narrow attributes read through other objects by
      what the receiver is known to be (`x = Foo()`, `def f(x: Foo)`,
      `isinstance`); loop variables over the function's own containers;
      results of the analyzed code's functions that return a new
      container; callees that keep none of their arguments. Done so far
      (for the changelog): an attribute written through an object of a
      known class (`m: Meter`, `g = Gauge()`, `Optional[Meter]`) is
      followed to the reads through objects of its class family and of
      no known class, not through those of unrelated classes (an object
      of a class with `__getattr__`/`__setattr__` stays by name); a
      container given to functions of the analyzed code that keep no
      reference to their parameter (through the calls they make in turn;
      a coroutine only once awaited) stays the function's own, so a
      later `d[k] = v` is followed; an item that is a plain value
      (`len(x)`, `",".join(...)`, a comparison, an f-string), names bound
      from a tuple of new containers (`rows, conf = [], {}`), and a
      container only iterated (`next(... for ...)`, `enumerate(rows)`,
      `zip`, a logging call, `"".join(rows)`) no longer make a container
      shared; `for row in rows: row[k] = v` (also `enumerate(rows)`,
      `rows.values()`, `rows.items()`) on the function's own container is
      a write into its items, unless the items are kept elsewhere. On the
      300 commits: 21,847 places to 21,136, fewer in 94 runs and more in
      5 (writes followed further, to callers), 4 runs complete (none
      before). Then a search from each such
      write to every place the object can be reached from replaced most of
      these rules (`docs/adr/0005-object-references.md`), and the callers
      of a changed method are found by the class of the object: of 63
      random partial commits 51 are complete, of 48 with unresolved call
      names 15 (none before), of the 48 largest 14 (4 before).
- [x] Say how much of the changed flow a report follows instead of only
      partial or complete (31 runs partial only for writes have one place
      left). Done: `completeness.flow`, and the partial status says it.
- [x] UNKNOWN: callees that stop at a branch on an unknown value (first
      cause of 56,700 cases), mostly questions about outside values
      Explore did not answer within its budget. Done: the questions
      still open after the last round get made-up answers, the same for
      both versions, and many more operations follow a value from
      outside (changelog; 150 commits: 34,875 UNKNOWN cases to 19,587). What
      is left is in BACKLOG ("From the work on UNKNOWN cases"). Before
      that: questions
      that differ only in a plain value (`'K' in cfg` for each key a loop
      checks, `x == 'a'` / `x == 'b'`) are also asked as one family
      ("every key is there") once two of them come up (cfnb: unknown
      cases 498 to 134 and 394 to 146); conditions run at import (`CFG =
      load_config()`) no longer count as branches of the functions that
      read the result; a `for` over `(here, *here.parents)` follows the
      outside value as iteration does (factoid: 801 to 607); the round
      Explore keeps at the end is the one with the smaller share of
      unknown cases (stocking's `destination` kept its first round,
      5 unknown, over a last round that settled all 54 cases). Left: the
      long question chains of python-lsp-server's `m_initialize`
      (pluggy), and `bool(...)` of outside values (22,600 cases). Also
      done: a family's answer can be a value (`?x == *` is `'indexers'`),
      and the strings only one version compares are tried for it, so a
      value the change adds is reached (sabnzbd's `del_from_section`,
      lost on the 232-commit sample when families only answered yes or
      no); `Annotated[T, ...]`, the `numbers` classes and typing aliases
      bound under `if TYPE_CHECKING:` are read as types (inflect: 41 of
      59 cases UNKNOWN to none).
- [x] UNKNOWN: functions that return a closure whose code changed (13,200
      cases in 209 runs): call both closures with the same generated
      arguments. Done: a case may call what the entry returned
      (`then_call` in scenarios and cases, shown in the report and the
      verification prompt); Explore explores a returned `def` with the
      unknown cases that made it as a dimension and puts the cases that
      settle in their place, two levels deep (decorator factories); the
      nested functions are explored through the function that returns
      them; a parameter annotated `Callable[...]` gets a function from
      outside, not numbers. On the 12 runs with the most such cases:
      2,105 cases of this rule to 1,159, all UNKNOWN 11,153 to 10,030.
      Left: returned lambdas, bound methods and objects that hold
      functions (liesel's `Var`), results that hold an outside value on
      one side and a list of it on the other.
- [x] Module-level definitions chosen at import time (`if
      os.getenv(...): def f(...)` / `else:`) give several call targets
      (uwsm's `main`, 64 cases). Done for tests that read the
      environment or the platform directly; a test on a class attribute
      computed from the environment (uwsm 5d216ec4's `DebugFlag.debug`)
      still gives two targets.
- [x] Explore gives the many `str` parameters of a large function the
      same first candidate (guillaumemeyer's `rewrite`); vary it by the
      values each parameter is compared with. `rewrite` now has 12
      changed cases.
- [x] Inputs hold the parameters of both versions, so a renamed parameter
      lands in the other version's `**kwargs` (rlm's `PrimeREPL`). Kept
      as it is: a caller that passes the new name does reach the old
      version's `**kwargs`.
- [x] `PurePosixPath.parts` and the other `pathlib` items of BACKLOG
      (claude-obsidian; PocketFlow's stubs about a `Path` of known text).
      Pure paths of known text are computed; a path is never None and
      always true; Explore tries `wiki/page.md`-like inputs for code that
      makes paths; `os.path.expanduser("~...")` is an outside value.
- [x] Real findings still lost since 0.8.0: python-lsp-server's
      `m_initialize`, found again with the 0.9.0 build (the new version
      adds `foldingRangeProvider`, 7 cases, medium). Found again before:
      watermarks-remover's `rewrite`, and stocking-texture-tool's
      `export` (the items of a module constant a parameter is looked up
      in are tried for it; a branch the input decides before the
      versions call different outside functions is a branch change, no
      longer unknown). In the run of the 120 labelled commits, `export`
      is a branch change only: the case that reached a different
      exception type was not sampled (PILOT.md, "Precision of
      findings").
- [x] Readers of a changed module or class value were only named in the
      notes; Explore now runs them, as near as the callers of a changed
      function (BACKLOG).
- [ ] Precision: 20 findings that differ only for made-up values remain
      (13 low, 7 medium). Decide whether `summary.md` and `--strict` hide
      low-confidence findings by default.
- [x] Explore gives different results between runs (which stub answers it
      tries depends on earlier cases; ui-ux-pro-max lost and regained 5
      cases): a deterministic mode for CI, or a fixed order. The order is
      fixed already; the differences come from the two time limits (the
      run's `--explore-seconds`, and each function's share of the time
      left for its stub rounds). Steps do not stand in for time (the
      median function runs 190,000 steps a second, slow ones 2,000 to
      10,000), so `--explore-seconds 0` is the deterministic mode: two runs
      of liesel and julep on 4 threads gave the same explorations
      (SIMULATION.md). Explore is faster instead, so that the limits cut
      less: on 20 commits, rounds cut by time went from 26 to 3.
- [x] Explore could stop a function early when its first cases all end
      UNKNOWN with the same reason (Sakura's UI methods). A round stops
      after at least 8 cases when every pair of values of two dimensions
      was tried and every case ended UNKNOWN for one reason (a rule, or
      why one version stopped: Sakura's new version cannot build `self`).
      Sakura 26.7 s to 20.4 s with the same settled cases; on the 20
      commits only explorations whose cases were all UNKNOWN changed
      (6 runs, 20 functions). Every single value tried was not enough: a
      stub round of uwsm settled cases only for some answers together.
- [x] Memory: the heaviest runs peak at 4 to 7.7 GB (1Cat-vLLM, cinder,
      PraisonAI). 1Cat-vLLM: peak 7.97 GB to 7.2 GB (heap in use 7.1 to
      5.8 GB): callables keep a hash of their syntax and text instead of
      a copy of every definition, and large commits run both call graphs
      (PyCG, the peak) before either flow graph. The flow's link ids, the
      report's size and the allocator's fragmentation are in BACKLOG.
- [x] Speed (found while measuring the above): whether a callee's code
      changed was checked over every flow node, and the mutation analyses
      a run asks for itself, the paths of nodes and the names re-exports
      lead to were found again in every run. 20 commits 211 s to 167 s
      with the same findings (bptk 42.7 s to 14.2 s, jinja 11.4 s to
      7.0 s).
