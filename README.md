# RippleDiff

[![CI](https://github.com/canyoupleasecreateanaccount/RippleDiff/actions/workflows/ci.yml/badge.svg)](https://github.com/canyoupleasecreateanaccount/RippleDiff/actions/workflows/ci.yml)
[![PyPI](https://img.shields.io/pypi/v/ripplediff)](https://pypi.org/project/ripplediff/)
[![Python](https://img.shields.io/pypi/pyversions/ripplediff)](https://pypi.org/project/ripplediff/)
[![Downloads](https://static.pepy.tech/badge/ripplediff)](https://pepy.tech/project/ripplediff)
[![Downloads/month](https://img.shields.io/pypi/dm/ripplediff)](https://pypistats.org/packages/ripplediff)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue)](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/LICENSE)
[![Coverage](https://img.shields.io/badge/coverage-80%25-yellowgreen)](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/TEST_PLAN.md)
[![No LLM](https://img.shields.io/badge/runtime-no%20LLM-lightgrey)](#how-this-project-is-built)

**Interactive behavioral diff for Python pull requests.** RippleDiff compares two Git commits and shows what the change does, not only which lines moved: who calls the changed code, where its values flow, and which inputs now produce a different result, branch or exception. It never runs the analyzed code, needs no LLM and writes one offline HTML report.

**Status:** pre-release (v0.9). Rust core, local-first, Apache-2.0.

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
- **Explore.** `--explore` (or the report's *Explore all functions* button) generates inputs for the changed functions, their callers and callees: boundary numbers from the code and their neighbours, strings the code compares against, Enum members, dataclass fields, dates, containers, and return values for calls it cannot simulate. It runs each case on both versions and lists the inputs whose output, branch or exception differs. A parameter of a class it cannot build that the function only passes on (`request: Request`, `app: FastAPI`) gets a value from outside the analyzed code, and a route defined inside a factory (`def create_app(): ... @app.get("/")`) runs with the factory's variables.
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
| The same commits, rerun for 0.9.0 | 2,097 | 3,821 | 3,259,686 | 25.1% → 23.4%‖ |

UNKNOWN is the share of explored cases that the evaluator could not finish on one of the versions. It never turns into a guess: the case is reported as unknown with its reason. \*Measured before the fixes that pilot led to; 200 of its repositories rerun afterwards went from 50.4% to 48.6%. †On the 197 runs every build finished, new code apart; 23.5% with the new code Explore runs alone, as the 0.7.0 rerun counts it. ‡41.4% on the 3,290 commits of the earlier pilots with the build before the FastAPI and ML rounds; on the 3,233 commits that finished in both runs, 41.4% → 29.8%. §On the 3,769 commits that finished in both runs, from the rerun after 0.7.0; complete reports went from 37.4% to 38.5%. ‖On the 3,768 commits that finished in both runs, from the rerun after 0.8.0; complete reports went from 38.5% to 38.9%, and output-changed cases from 9,459 to 15,280. The output and error changes that each rerun adds are checked against the code, and the false ones found so far were fixed ([`scripts/pilot/check.py`](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/scripts/pilot/check.py)).

The evaluator is checked against CPython: 4,189 cases in 65 battery files (about 1,780 Python functions and classes, from arithmetic to generators, objects and `match`; 2,196 of the cases are a table of integer edge values) run in both and must give the same value and exception type, and a differential fuzzer generates random functions and compares them the same way. The Rust test suite has 82 unit, 294 CLI, 11 hardening, 11 resource-limit and 2 report tests plus a browser end-to-end test of the offline report; line coverage is 85.0% (91% of functions; [docs/TEST_PLAN.md](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/TEST_PLAN.md)).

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
  "scenario_version": "0.1",
  "id": "checkout-30",
  "entry": "shop.api.checkout",
  "inputs": {"price": 100.0, "discount": 0.30},
  "stubs": {"shop.external.get_fee": 2}
}
```

`ripplediff scenario-template --repo . --base origin/main --entry shop.api.checkout` writes a skeleton with the entry's parameters and the calls that need a stub. Run scenarios with `analyze --scenario <file>` (repeatable). A parameter without an input uses its literal default; a call without a stub to code outside the subset makes dependent values `UNKNOWN`. See the [scenario schema](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/schema/scenario.schema.json).

## In CI

[`examples/ci/github-actions.yml`](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/examples/ci/github-actions.yml) runs RippleDiff on `pull_request` with a read-only token, uploads the report as an artifact and appends `summary.md` to the job summary; [`examples/ci/Jenkinsfile`](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/examples/ci/Jenkinsfile) does the same in Jenkins. The analyzed code is never executed.

The analysis is `partial` when something may hide part of this change: a changed file that could not be analyzed, a call PyCG lost track of inside a changed function, an unresolved call (or an unanalyzed file) that uses the name of a changed function or of one of its callers and could call it (calls on values from outside the analyzed code, such as `client.get()` on an `httpx` client, calls with arguments the function does not take, method calls on an object of a class that does not define it, and `self.save()`, or `c.save()` for a parameter `c: Cache` annotated with a class of the analyzed code, when that class, its bases and subclasses do not define it do not count), a changed value written to an attribute, an item or a `global` or `nonlocal` name that the flow does not follow from there, a construct the flow does not model (a loop that does not settle, an unsupported statement) in a function the changed values reach, or a truncated traversal. The flow follows a write into a list, dict, set or array the function made itself and has not handed out (`out['v'] = x`, `rows.append(x)`), a write into an attribute of `self` to the reads of that attribute when the analyzed code holds all of them (classes of the analyzed code without bases, decorators or attribute hooks from elsewhere, `self` not handed to code from elsewhere), and a write into an attribute of another object (`state.total = v`), or of `self` in a class that code from elsewhere may also read (a base class from elsewhere such as `nn.Module`, a dataclass), to every read of an attribute of that name in the analyzed code (at most 20 of them, not counting reads through `self` in unrelated classes, no custom `__setattr__` on the way; an assignment to a property goes into its setter). It also follows writes into module-level dicts, lists and sets and into names rebound through `global` or `nonlocal` to every read of them (also through the module, `config.CACHE`, or another name of the object, `ALIAS = CACHE`), writes into an item of an item (`d[a][b] = v`) when no object on the way may be held elsewhere, and writes into the object a parameter gives back to the callers' objects (in a function no analyzed code calls, such as a route, what it leaves there is an output). Reads by a computed name (`getattr(obj, name)`, `vars(obj)`, `obj.__dict__`) are reads of every attribute when there are at most 10 of them, all in functions; more stop the writes of public attributes. Tests, examples, docs and benchmarks are outside the scope, as they are for Explore: a gap there is a note. `completeness.reasons` says which; gaps elsewhere in the repository are listed in `completeness.notes` and do not make it partial.

Exit codes: `0` report written (the analysis may be partial, see `completeness`), `2` invalid input, `3` analysis failure, `4` report write failure, `5` partial analysis with `--strict`, `130` stopped by Ctrl-C or a termination signal (the copies of the commits in the temporary directory are removed). A zero exit code is not a statement that the change is safe.

## Options

`--base <ref>` (required), `--head <ref>` (default `HEAD`), `--comparison merge-base|direct`, `--repo <dir>` (the top-level directory of the repository; it may belong to another user, as a checkout mounted into a container does), `--source-root <dir>`, `--out <dir>` (default `ripplediff-report`; refuses directories with unrelated files, and links or directories under a report name), `--patch <file>` (instead of `--head`: a patch applied to `--base` in memory; nothing is checked out or run), `--symbol <name>`, `--scenario <file>`, `--explore`, `--explore-cases <n>` (default 64), `--explore-functions <n>` (default 100), `--explore-seconds <n>` (default 60), `--explore-threads <n>` (default: the number of cores, at most 4), `--pycg-cap <n|auto>` (default `auto`), `--cache-dir <dir>` (keeps each commit's call graph, so the next run on that commit skips PyCG), `--graph scope|full`, `--max-nodes <n>`, `--no-html`, `--artifact-url <https URL>`, `--strict`. `ripplediff analyze --help` describes each.

## Limitations

- Python only; other languages are planned through adapters.
- Dynamic dispatch, `getattr` with computed names, dynamic imports and calls outside the snapshot are unresolved or external, never guessed.
- Explore cannot build objects whose constructors take other complex objects (for example a framework's request context): a function that only passes such a parameter on gets a value from outside for it, and one that reads its attributes is skipped.
- A file nested deeper than 200 levels (brackets, blocks or one chain of operators) is skipped with diagnostic `RD103`; Python itself stops at 200 brackets.
- In a partial clone the files of both commits must be in the local store: RippleDiff never fetches and names the fetch to run.
- Reports grow with the scope: a helper with hundreds of callers in a large package gives a report of tens of MB (it still opens in about a second; the graph shows the nearest nodes first).
- Module names come from `--source-root`: imports written from above it (`from src.pkg import f` with `--source-root src`) resolve to nothing, so the analysis is partial with diagnostic `RD105`, which names the source root to use.
- Memory grows with the size of the code base: a commit with 50 MB of Python (3,000 files) needs about 7 GB. Above 20 MB PyCG keeps fewer objects per value (`--pycg-cap`, diagnostic `RD304`), so more calls are unresolved.
- A call for which PyCG gives more than 32 possible targets is unresolved, not followed. Value-flow detail and the simulation bundle are kept for the 400 functions in scope nearest to the change (diagnostic `RD402` counts the rest); on datalad, with 1,200 functions in scope, the report is 88 MB and the run needs 1.3 GB of memory.

## How this project is built

RippleDiff is a vibe-coding project, and we say so openly. The design documents, fixtures, prototype and code are written largely with AI coding assistants, directed and reviewed by the maintainer. Nothing about this is hidden: commits made with an assistant carry a `Co-Authored-By` trailer.

This applies to how the tool is built, not to what it does. RippleDiff itself uses no LLM at runtime. Its results come from deterministic analysis and are checked against trusted fixtures and oracles, not taken on trust. Treat the code like any other young open-source project: read it, run the tests and report what is wrong.

## Documentation

[Design (SDD)](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/SDD.md) · [Roadmap](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/ROADMAP.md) · [Report guide](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/REPORT_GUIDE.md) · [Simulation subset](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/SIMULATION.md) · [Pilots](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/PILOT.md) · [Test plan](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/TEST_PLAN.md) · [ADRs](https://github.com/canyoupleasecreateanaccount/RippleDiff/tree/HEAD/docs/adr) · [Changelog](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/CHANGELOG.md) · [Contributing](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/CONTRIBUTING.md) · [Security](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/SECURITY.md) · [Open-source policy](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/docs/OPEN_SOURCE.md)

Developing the report: the HTML report embeds `assets/report/` (`app.js`, `app.css` from `frontend/`, and `simulator.wasm` from `wasm/`). After changing the evaluator or the frontend, run `scripts/build-report-assets.sh` (needs the `wasm32-unknown-unknown` target, Node.js and npm) and commit the outputs; the browser test fails on stale assets.

Licensed under [Apache-2.0](https://github.com/canyoupleasecreateanaccount/RippleDiff/blob/HEAD/LICENSE). Copyright Yurii Abramenko.
