# RippleDiff

[![CI](https://github.com/canyoupleasecreateanaccount/RippleDiff/actions/workflows/ci.yml/badge.svg)](https://github.com/canyoupleasecreateanaccount/RippleDiff/actions/workflows/ci.yml)
[![PyPI](https://img.shields.io/pypi/v/ripplediff)](https://pypi.org/project/ripplediff/)
[![Python](https://img.shields.io/pypi/pyversions/ripplediff)](https://pypi.org/project/ripplediff/)
[![Downloads](https://static.pepy.tech/badge/ripplediff)](https://pepy.tech/project/ripplediff)
[![Downloads/month](https://img.shields.io/pypi/dm/ripplediff)](https://pypistats.org/packages/ripplediff)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue)](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/LICENSE)
[![Coverage](https://img.shields.io/badge/coverage-88%25-green)](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/TEST_PLAN.md)
[![No LLM](https://img.shields.io/badge/runtime-no%20LLM-lightgrey)](#how-this-project-is-built)

**Interactive behavioral diff for Python pull requests.** RippleDiff compares two Git commits and shows what the change does, not only which lines moved: who calls the changed code, where its values flow, and which inputs now produce a different result, branch or exception. It never runs the analyzed code, needs no LLM and writes one offline HTML report.

**Status:** stable (v1). The options, exit codes, scenario files and `analysis.json` keep their meaning in every 1.x version ([what programs can rely on](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/INTERFACE.md)); [supported versions](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/SECURITY.md#supported-versions). Rust core, local-first, Apache-2.0.

## Install

```bash
pip install ripplediff
```

The wheel contains the `ripplediff` executable and needs neither Rust nor Node. Git must be installed. To build from source: `cargo build --release` (Rust 1.100, pinned in `rust-toolchain.toml`).

## Quick start

```bash
# The contribution of the current branch, as a pull request would show it
ripplediff analyze --repo . --base origin/main --explore

# Two exact commits; a src/ layout
ripplediff analyze --repo . --base a1b2c3 --head d4e5f6 --comparison direct --source-root src --explore

# A patch that is not committed (git diff, git format-patch or diff -u), applied to a commit in memory
git diff > change.patch
ripplediff analyze --repo . --base HEAD --patch change.patch --explore
```

Open `ripplediff-report/report.html` in a browser. The directory also holds `analysis.json` (machine-readable, [schema](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/schema/analysis.schema.json)) `summary.md` (for a pull request comment or a CI job summary) and `verify-prompt.md` (the findings and the code of both versions, to paste into an LLM for a second check; the report's *Check with an LLM* button copies it).

## What it shows

- **Impact.** Added, removed and modified functions, classes and modules (formatting-only edits are not changes), their direct and transitive callers from a call graph of each commit ([PyCG](https://github.com/vitsalis/PyCG)), and independent change sets when a pull request mixes unrelated changes.
- **Value flow.** Where a changed function's result goes: assignments, arguments, returns, conditions and the code they guard, and for each caller whether the value reaches it (`PROVEN`, `NONE` or `UNKNOWN` with the reason).
- **Before/after values.** A scenario runs an entry function in both versions with your inputs and records every intermediate value and branch. The report recomputes it in the browser as you edit inputs.
- **Explore.** `--explore` (or the report's *Explore all functions* button) generates inputs for the changed functions, their callers and callees: boundary numbers from the code and their neighbours, strings the code compares against, Enum members, dataclass fields, dates, containers, and return values for calls it cannot simulate. It runs each case on both versions and lists the inputs whose output, branch or exception differs. A parameter of a class it cannot build that the function only passes on (`request: Request`, `app: FastAPI`) gets a value from outside the analyzed code, and a route defined inside a factory (`def create_app(): ... @app.get("/")`) runs with the factory's variables. Functions whose run executes the same code in both versions (a changed docstring, comment or annotation) are not run, and the report says so.
- **Likely errors.** A call that no longer fits the function it calls, a name that was renamed in one place only, an attribute that nothing sets: when cases end with such an error in the new version alone, and the code shows that no input avoids it, the report names the line first.
- **How far to trust a difference.** Each changed output or error has a confidence with its reason: `high` when no value was made up for code outside the repository, `medium` when the change relies on such values, `low` when a made-up value of the wrong kind can cause it.
- **Outside code used differently.** When the versions call code outside the repository differently (`requests.get(url, timeout=5)` became `timeout=9`), nobody can say without that code which results change. The report lists such cases apart from the findings, with both calls.
- **Configuration and secrets.** Every file the change touches is read, not only Python. In YAML (Kubernetes manifests, Helm values and templates, Compose files) the report lists what the change makes different by kind: resource requests and limits, replicas and autoscaling, probes and health checks, timeouts and retries, environment variables (values of names like `*_TOKEN` hidden) and images, each with its old and new value and whether a number, quantity or duration went up or down (`resources.limits.memory 512Mi → 1Gi, increased`). Lines the change adds are checked for secrets: keys and tokens of known services (AWS, GitHub, GitLab, Slack, Google, Stripe, OpenAI, Anthropic, Hugging Face, npm, PyPI), private keys, passwords in connection strings and random-looking values assigned to names like `password` or `api_key`. A secret is shown redacted (first characters and length) and is diagnostic `RD601`; one in tests, documentation or examples has confidence `low`, and when all are, `RD601` is a note. Translation files and placeholder values (`your_api_key`, `not-a-secret`) are left out.
- **What Explore cannot compare.** A new function has no old version: Explore runs it alone and says what it raises on which inputs (`raises KeyError in 4 case(s), for example ... with meta={}`), marked as new code, not as a difference. A changed module or class body (a constant, a settings class, a pydantic field, an `Enum` member) lists each changed name with its old and new value and the functions that read it. A changed test lists the checks it removed, added or gave another expected value, new `skip`/`xfail` markers and the analyzed functions it calls, marking those this change touches.

Explore on humanize [#173](https://github.com/python-humanize/humanize/pull/173) found the regression the PR introduced, without a single scenario: `naturaldelta(timedelta(days=-1, seconds=86399))` returns `'a day'` before and `'a second'` after.

## Tested on real code

RippleDiff has been run on 3,821 merged pull-request commits from 2,097 open-source Python projects, without executing any of their code ([docs/PILOT.md](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/PILOT.md)):

| Pilot | Projects | Pull requests | Explored cases | UNKNOWN |
|---|---|---|---|---|
| humanize, semver, dateutil, requests, ten projects of different kinds | 14 | 35 | | |
| Regression suite (rerun after every change) | 153 | 446 | 484,953 | 52.7% → 43.6% |
| 110 other libraries | 110 | 330 | 387,142 | 44.1% |
| 1,000 repositories from GitHub search | 948 | 1,852 | 1,204,883 | 48.0%* |
| FastAPI services and ML projects (rerun after each round of fixes) | 100 | 200 | 186,689 | 47.3% → 25.4%† |
| All pilot commits since the regression suite, rerun for 0.7.0 | 1,767 | 3,491 | 3,111,484 | 41.4% → 29.5%‡ |
| The same commits, rerun after 0.7.0 | 1,767 | 3,491 | 3,107,203 | 29.5% → 27.3% |
| These and 330 commits of the pilot base, rerun for 0.8.0 | 2,097 | 3,821 | 3,277,467 | 27.1% → 25.7%§ |
| The same commits, rerun for 0.9.0 | 2,097 | 3,821 | 5,852,178 | 25.5% → 6.6%‖ |

UNKNOWN is the share of explored cases that the evaluator could not finish on one of the versions. It never turns into a guess: the case is reported as unknown with its reason. \*Measured before the fixes that pilot led to; 200 of its repositories rerun afterwards went from 50.4% to 48.6%. †On the 197 runs every build finished, new code apart; 23.5% with the new code Explore runs alone, as the 0.7.0 rerun counts it. ‡41.4% on the 3,290 commits of the earlier pilots with the build before the FastAPI and ML rounds; on the 3,233 commits that finished in both runs, 41.4% → 29.8%. §On the 3,769 commits that finished in both runs, from the rerun after 0.7.0; complete reports went from 37.4% to 38.5%. ‖On the 3,767 commits that both 0.8.0 and 0.9.0 finished; complete reports went from 38.5% to 75.0%. Another 7.7% of the cases say that the versions use outside code differently, which 0.8.0 called UNKNOWN or did not see. The output and error changes that a rerun adds are checked against the code (all of them up to the first rerun for 0.9.0, a sample in the last one), and the false ones found so far were fixed ([`scripts/pilot/check.py`](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/scripts/pilot/check.py)).

The evaluator is checked against CPython: 8,085 cases in 202 battery files (about 5,700 Python functions and classes, from arithmetic to generators, objects and `match`; 2,196 of the cases are a table of integer edge values) run in both and must give the same value and exception type, and a differential fuzzer generates random functions and compares them the same way. The Rust test suite has 170 unit, 341 CLI, 11 hardening, 14 resource-limit, 5 acceptance, 5 interface and 2 report tests plus a browser end-to-end test of the offline report; line coverage is 88.3% (91% of functions; [docs/TEST_PLAN.md](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/TEST_PLAN.md)).

## How it works

RippleDiff reads both commits as immutable snapshots (no checkout, hooks, filters or fetching), parses them with Ruff's parser and builds a call graph and value flow per function. Simulation walks the syntax tree with a bounded evaluator for a large Python subset, checked against CPython: numbers, strings, containers, Enums, dataclasses and classes, Decimal and dates, closures and decorators, exceptions and formatting. A call into code outside the repository (`requests.get(url)`) gives a placeholder that says where the value came from, and the run goes on; whatever needs the real value (network, files, an unmodeled library) is `UNKNOWN` with a reason, never a guessed value. Details: [docs/SIMULATION.md](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/SIMULATION.md).

The report is a single file that opens from disk with no server and no network access (its Content-Security-Policy blocks it and allows only the page's own script, by hash). It contains source code and values from the repository: share it like the code itself.

## With an AI agent

An agent skill runs RippleDiff for you: it installs it with pip, runs it on the change, checks every reported difference against the code of both versions and writes a short report (likely regressions, confirmed intended changes, false results, what was not checked). In Claude Code:

```text
/plugin marketplace add canyoupleasecreateanaccount/RippleDiff
/plugin install ripplediff@ripplediff
```

Then ask, for example, "check this branch against main with RippleDiff". For other agents, copy [`plugins/ripplediff/skills/ripplediff`](https://github.com/canyoupleasecreateanaccount/RippleDiff/tree/HEAD/plugins/ripplediff/skills/ripplediff) (a plain `SKILL.md` and a helper script) into the agent's skills directory, for example `~/.claude/skills/ripplediff`. The skill only guides the agent; RippleDiff itself still uses no LLM.

## Scenarios

```json
{
  "scenario_version": "1.0",
  "id": "checkout-30",
  "entry": "shop.api.checkout",
  "inputs": {"price": 100.0, "discount": 0.30},
  "stubs": {"shop.external.get_fee": 2}
}
```

`ripplediff scenario-template --repo . --base origin/main --entry shop.api.checkout` writes a skeleton with the entry's parameters and the calls that need a stub. Run scenarios with `analyze --scenario <file>` (repeatable). A parameter without an input uses its literal default; a call without a stub to code outside the subset makes dependent values `UNKNOWN`. See the [scenario schema](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/schema/scenario.schema.json).

## In CI

[`examples/ci/github-actions.yml`](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/examples/ci/github-actions.yml) runs RippleDiff on `pull_request` with a read-only token, uploads the report as an artifact and appends `summary.md` to the job summary; [`examples/ci/Jenkinsfile`](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/examples/ci/Jenkinsfile) does the same in Jenkins. The analyzed code is never executed.

The analysis is `partial` when something may hide part of this change: a changed file that could not be analyzed, a call PyCG lost track of inside a changed function, an unresolved call (or an unanalyzed file) that uses the name of a changed function or of one of its callers and could call it, a changed value written to an attribute, an item, a `global` or a `nonlocal` name whose reads the analysis cannot all find, a construct the flow does not model (a loop that does not settle, an unsupported statement) in a function the changed values reach, or a truncated traversal.

For a call without a target the analysis looks for what its object or function may be, through every reference the analyzed code has to it: assignments, containers, attributes, arguments, results, tables of classes and functions (`KINDS[kind]()`), callbacks (`pool.submit(done, row)`), methods taken by a computed name (`getattr(self, "visit_" + kind)`) and classes given to outside code (`session.query(User).first()`). What it finds are possible callers in the graph; when everything is found and none of it is the changed function, the call does not count. For a function nothing in the analyzed code calls, a call on its argument is a possible call of the up to three classes with a method by that name.

A write is followed the same way: from the object written to every read of it, whichever names, containers and attributes hold it, in any function. Two calls of a function that makes a new object give two objects, unless it keeps them (a cache, a module-level container). What code outside the analyzed code may do with an object it got is a note and not a gap. What stays a gap: objects of unknown origin, code run from text (`exec`), attribute hooks (`__setattr__`), names a module reads while it is imported, and searches over their limit (an object used through tens of thousands of references). Tests, examples, docs and benchmarks are outside the scope, as they are for Explore: a gap there is a note. `completeness.reasons` says which; gaps elsewhere in the repository are listed in `completeness.notes` and do not make it partial.

Exit codes: `0` report written (the analysis may be partial, see `completeness`), `2` invalid input, `3` analysis failure, `4` report write failure, `5` partial analysis with `--strict`, `130` stopped by Ctrl-C or a termination signal (the copies of the commits in the temporary directory are removed). A zero exit code is not a statement that the change is safe. What stays the same between versions is in [docs/INTERFACE.md](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/INTERFACE.md).

## Options

`--base <ref>` (required), `--head <ref>` (default `HEAD`), `--comparison merge-base|direct`, `--repo <dir>` (the top-level directory of the repository; it may belong to another user, as a checkout mounted into a container does), `--source-root <dir>`, `--out <dir>` (default `ripplediff-report`; refuses directories with unrelated files, and links or directories under a report name), `--patch <file>` (instead of `--head`: a patch applied to `--base` in memory; nothing is checked out or run), `--symbol <name>`, `--scenario <file>`, `--explore`, `--explore-cases <n>` (default 64), `--explore-functions <n>` (default 100), `--explore-seconds <n>` (default 60), `--explore-threads <n>` (default: the number of cores, at most 4), `--pycg-cap <n|auto>` (default `auto`), `--cache-dir <dir>` (keeps each commit's call graph, so the next run on that commit skips PyCG), `--graph scope|full`, `--max-nodes <n>`, `--no-html`, `--artifact-url <https URL>`, `--strict`. `ripplediff analyze --help` describes each.

## Limitations

- Python only; other languages are planned through adapters.
- Dynamic dispatch, `getattr` with computed names, dynamic imports and calls outside the snapshot are unresolved or external, never guessed.
- Explore tries a limited number of generated inputs. "Unchanged" means that no tried input showed a difference, not that there is none; the report says how many of the changed statements the inputs ran, and which lines none of them came to. By default it runs at most 100 functions, the nearest to the change first, with the work of about 60 seconds of one core, and lists the others as not run (`--explore-functions`, `--explore-seconds`). On 1,158 of 3,767 pilot commits more functions than that were in reach.
- When Explore cannot build the object a method needs (its constructor fails on every made-up value), the method is not compared.
- A file nested deeper than 200 levels (brackets, blocks or one chain of operators) is skipped with diagnostic `RD103`; Python itself stops at 200 brackets.
- In a partial clone the files of both commits must be in the local store: RippleDiff never fetches and names the fetch to run.
- Reports grow with the scope. `report.html` is 4 MB for a small change (nearly all of it the simulator) and holds its data compressed: on datalad, with 31 changed functions, 143 MB of `analysis.json` make a page of 22 MB that opens in 2 seconds and takes 500 MB of the browser's memory. From 1 GB of `analysis.json` on a browser may fail; RippleDiff warns about such a page, `--symbol` limits the report to one changed function, and `summary.md` stays small.
- Module names come from `--source-root` and from the imports of the repository: packages below `src/`, `lib/` or `backend/` (also several of them, `core/src/app` and `web/src/app`) get the names the code imports them by, and diagnostic `RD107` lists them. A module that two directories hold keeps its path as its name, and `RD106` says which imports then lead nowhere. Imports written from above it (`from src.pkg import f` with `--source-root src`) resolve to nothing, so the analysis is partial with diagnostic `RD105`, which names the source root to use.
- Memory grows with the size of the code base. Half of 200 pilot runs needed at most 115 MB and 90% at most 900 MB, but the largest pilot projects (vLLM: 50 MB of Python in 3,000 files) need more than 13 GB with `--explore`. Above 20 MB PyCG keeps fewer objects per value (`--pycg-cap`, diagnostic `RD304`), so more calls are unresolved.
- A call for which PyCG gives more than 32 possible targets is unresolved, not followed, unless the call is in a changed function and RippleDiff's own search finds all of them (at most 100). Value-flow detail and the simulation bundle are kept for the 400 functions in scope nearest to the change (diagnostic `RD402` counts the rest).

## How this project is built

RippleDiff is a vibe-coding project, and we say so openly. The design documents, fixtures, prototype and code are written largely with AI coding assistants, directed and reviewed by the maintainer. Nothing about this is hidden: commits made with an assistant carry a `Co-Authored-By` trailer.

This applies to how the tool is built, not to what it does. RippleDiff itself uses no LLM at runtime. Its results come from deterministic analysis and are checked against trusted fixtures and oracles, not taken on trust. Treat the code like any other young open-source project: read it, run the tests and report what is wrong.

## Documentation

[Stable interface](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/INTERFACE.md) · [Design (SDD)](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/SDD.md) · [Roadmap](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/ROADMAP.md) · [Report guide](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/REPORT_GUIDE.md) · [Simulation subset](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/SIMULATION.md) · [Pilots](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/PILOT.md) · [Test plan](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/TEST_PLAN.md) · [ADRs](https://github.com/canyoupleasecreateanaccount/RippleDiff/tree/HEAD/docs/adr) · [Changelog](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/CHANGELOG.md) · [Contributing](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/CONTRIBUTING.md) · [Security](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/SECURITY.md) · [Open-source policy](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/OPEN_SOURCE.md)

Developing the report: the HTML report embeds `assets/report/` (`app.js`, `app.css` from `frontend/`, and `simulator.wasm` from `wasm/`). After changing the evaluator or the frontend, run `scripts/build-report-assets.sh` (needs the `wasm32-unknown-unknown` target, Node.js and npm) and commit the outputs; the browser test fails on stale assets.

Licensed under [Apache-2.0](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/LICENSE). Copyright Yurii Abramenko. Third-party parts and their licenses are in [NOTICE](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/NOTICE).
