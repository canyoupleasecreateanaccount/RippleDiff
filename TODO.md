# TODO for 1.0.0

1.0.0 is the first stable version: what it prints and writes can be built
on, and it was tried on pull requests nobody tuned it for. This file says
what is needed for that. Problems with numbers and examples are in
[docs/BACKLOG.md](docs/BACKLOG.md), what each release changed in
[CHANGELOG.md](CHANGELOG.md), the release steps in
[docs/RELEASING.md](docs/RELEASING.md).

## 1. A corpus of 10,000 new pull requests, chosen by field

Why a new one. Rules were written and tuned on the 3,821 commits the
releases were measured on. A check on 200 commits of repositories no run
had seen shows no sign that this flatters the numbers of the same kind of
project (83% complete and 3.9% UNKNOWN, against 87% and 5.5% on the 330
commits of the same search that were used), but it says nothing about
other kinds. The base in [`research/pilot-base`](research/pilot-base/README.md)
(10,548 commits of 5,491 repositories) came from a search by stars, so it
follows what is popular now. The dependencies of 400 of its repositories,
picked at random:

| Field | Share of the base | New pull requests |
|---|---|---|
| Web backends and APIs (Django, Flask, FastAPI, Odoo, Frappe) | 8% | 900 |
| Machine learning (PyTorch, TensorFlow, JAX, scikit-learn) | 20% | 700 |
| LLM apps and agents (model clients, LangChain, MCP) | 17% | 600 |
| Data engineering (Airflow, dbt, Spark, Dagster, Kafka) | 2% | 600 |
| Science and engineering (SciPy, astronomy, biology, chemistry, physics) | 4% | 600 |
| Cloud, containers and operations (boto3, Kubernetes, Ansible) | 3% | 600 |
| Developer tools and command line (linters, test tools, packaging) | 6% | 600 |
| Databases and storage (ORMs, drivers, caches, search) | under 1% | 500 |
| Networking, mail and protocols (SMTP, IMAP, DNS, gRPC, asyncio servers) | 1% | 500 |
| Libraries without dependencies (parsers, data structures, typing) | 19% (or none declared) | 500 |
| Data analysis and charts (pandas, Polars, Matplotlib, Plotly) | 2% | 450 |
| Security and cryptography | 1% | 450 |
| Home automation, IoT and hardware (Home Assistant, MicroPython) | 5% | 400 |
| Images, audio and video | 3% (with games) | 400 |
| Games, desktop and terminal interfaces | 1% | 400 |
| Finance, trading and accounting | 1% | 400 |
| Bots and chat (Discord, Telegram, Slack) | 1% | 350 |
| Scraping and browser automation | 4% | 350 |
| Maps and geodata | under 1% | 350 |
| Documents, office files and text processing | 4% | 350 |
| **Total** | | **10,000** |

The quotas are flatter than the use of Python on purpose: a field with
three commits says nothing about that field. Totals over all fields are
reported twice, as they are and weighted by the shares in the base.

Done: [`research/corpus`](research/corpus/README.md), 10,000 pull requests
of 8,719 repositories.

- [x] Find the repositories: per field a list of topics, of libraries a
      project depends on and of known project lists; the field is then
      decided from the dependency files, not from the search that found
      it, and 100 of these decisions are checked by hand (89 are right).
- [x] Rules for a commit: a merged pull request; 8 to 900 changed lines of
      Python outside tests, docs and examples; no change that only formats,
      retypes or bumps a version; at most two per repository; no
      repository that is in the present base; no forks or copies of
      another repository in the corpus.
- [x] In each field a spread that is written down: size of the change (a
      third each of 8 to 40, 41 to 150 and 151 to 900 lines), size of the
      repository (up to 35 Python files, up to 350, larger: files and not
      lines, as they are counted without fetching the code), year of the change (2019 to now), code
      with and without annotations, `asyncio`, a `src` layout and
      several packages in one repository.
- [ ] A set with known answers: at least 500 of the 10,000 are pull
      requests that broke something, found through a later one that fixes
      or reverts them and names them. Each has a note of what broke. They
      show how many real regressions the report names; so far only false
      findings were counted, not missed ones. (540 are found, the notes
      are written with the hand checks of each part; those of parts 1 to 4
      are in [`known-findings.tsv`](research/corpus/known-findings.tsv).)
- [x] Only names, commit ids, fields, notes and counts go into the
      repository (as in [`results/`](research/pilot-base/README.md)), no code. The code is fetched to be read, never installed or run.
- [x] Split before the first run: 2,000 commits (the same mix) are held
      out and run once, for the release. The other 8,000 are run in four
      parts of 2,000. Each part is measured before anyone looks at it,
      then studied and fixed; the first numbers of the next part show
      whether the fixes help code they were not written for.

## 2. What the runs have to show

The limits are a proposal; the first part of 2,000 tells whether they are
realistic. All are read off the held-out commits.

First numbers of part 1 (2,000 pull requests, before any fix for them):
99.8% of the runs finish, 87.6% of the reports are complete, 5.6% of the
cases are UNKNOWN, half of the runs take 8 s and 90% 70 s; 88 of 100
findings checked by hand are real. Per field:
[`research/corpus`](research/corpus/README.md). Part 2, with the fixes from
part 1: 99.7% finish, 88.0% complete, 6.0% UNKNOWN, half within 6.5 s and
90% within 67 s; 95 of 100 findings checked by hand are real. Part 3: 99.8%
finish, 89.2% complete, 4.2% UNKNOWN, half within 6.6 s and 90% within
70 s; 98 of 100 findings are real.

- [ ] At least 99% of the runs finish within 600 s and 12 GB, and none
      ends with a crash.
- [x] Findings of high and medium confidence: at least 90% of 300 checked
      by hand (15 per field) are real: 281 (94%), five per field in each of
      the first three parts.
- [x] Known regressions: the share the report names is measured and
      published, per kind of bug, with what kept the others from it: of
      276 that can be compared the repaired function is named in 79%
      ([`research/corpus`](research/corpus/README.md#known-regressions)).
- [ ] No known case of a wrong "same", "same code" or "complete". Each one
      found is fixed or named in the limitations.
- [ ] In every field, not only on average: at least 60% of the reports
      complete and at most 15% of the cases UNKNOWN.
- [x] Half of the runs take at most 10 s, 90% at most 60 s: on a quiet
      machine half take 2.1 s and 90% 22 s (150 pull requests of part 4;
      with three runs at once and builds next to them 6.6 s and 70 s).
- [ ] The fuzzers find nothing: 1,000 seeds of `scripts/fuzz/gen.py` and
      20,000 programs of `scripts/fuzz/flows.py`.

## 3. Known problems to fix first

From the final rerun for 0.9.0 (docs/BACKLOG.md has the details):

- [x] Say when no case ran the changed line (`changed_lines`,
      docs/SIMULATION.md). In a first look at 60 commits that is a third
      of the functions whose known cases are all "same" or "same error".
      Those get a further round with inputs that stand for any value;
      what still does not reach the line is to be looked at in the corpus.
- [x] The 14 real changes 0.8.0 found and 0.9.0 does not reach. 1.0.0
      names 11 in the same function again. Two are named in the function
      that changed (`to_ips` behind AlliN's `gen_ip`, `infer` behind
      Bert-VITS2's `generate_audio`), and uni-robot-agent's `_specs` gives
      the same in both versions.
- [ ] Functions beyond Explore's budget in 1,158 of 3,767 runs: prove more
      of them to run the same code, or give large changes more time.
- [ ] Functions whose every case fails with the same error (a fifth of all).
- [x] Reports a browser cannot open (over 500 MB), and the size of large
      reports in general: the page holds its data compressed (143 MB of
      `analysis.json` make a page of 22 MB), and one with 1 GB of data
      opens in 8 seconds.
- [ ] Memory and time of the static phase: vLLM, mlx-vlm and modelscope need
      over 11 GB, ludwig over 600 s. In 1.0.0 repositories of up to about
      70 MB of Python stay within 600 s and 12 GB.
- [ ] The time of a run: twice that of 0.8.0.

## 4. A stable interface

- [x] Schema 1.0 of `analysis.json`: go through every field, drop what
      nothing uses, then only add fields until 2.0. A test compares the
      schema with the released one (`tests/interface.rs`,
      `docs/schema/1.0`).
- [x] The same for the options, the exit codes, the scenario files and the
      diagnostic codes (`RD...`): list them in one document with what may
      change in a minor version ([docs/INTERFACE.md](docs/INTERFACE.md)).
- [x] Decide what `summary.md` and `--strict` do with findings of low
      confidence (of 3,147 functions with findings 651 have only such).
      They stay in every file, after the others and marked: two in five
      are real. `--strict` looks at `completeness` alone.
- [x] The acceptance list A01 to A13 of the design document, each with the
      test that shows it ([docs/TEST_PLAN.md](docs/TEST_PLAN.md)). A09 also
      in Firefox.
- [x] Version 1.0.0 in `Cargo.toml`, both lock files, the report's
      simulator, the CI examples and the plugin.
- [x] `Development Status :: 5 - Production/Stable` in `pyproject.toml`, the
      status line of the README, and what "supported" means (which versions
      get fixes: [SECURITY.md](SECURITY.md); how to report a wrong result:
      an issue template).
