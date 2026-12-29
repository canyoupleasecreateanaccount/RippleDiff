---
name: ripplediff
description: Find behavior changes and likely regressions in a Python pull request, branch or commit range with RippleDiff (pip install ripplediff), a static behavioral diff that simulates the changed functions on generated inputs without running the code. Use when asked to review a Python PR or diff for regressions, check what a change does to callers, or compare two commits' behavior. The skill installs RippleDiff, runs it, checks every reported difference against the code and writes a short report.
license: Apache-2.0
compatibility: Needs Python 3.9+ with pip, Git and a shell; the repository must be a local Git checkout.
---

# RippleDiff: behavioral diff of a Python change

RippleDiff compares two Git commits of a Python repository. It finds the changed functions, their callers and callees, generates inputs for them, runs each one on both versions in a bounded Python evaluator and lists the inputs whose returned value, branch or exception differs. It never executes the analyzed code and uses no LLM. Its findings are evidence to check, not verdicts: your job is to run it, check each finding against the code and report briefly.

## 1. Install

```bash
ripplediff --version 2>/dev/null || pipx install ripplediff
```

Without pipx, install into a virtual environment and call it by path: `python3 -m venv ~/.ripplediff && ~/.ripplediff/bin/pip install ripplediff`, then use `~/.ripplediff/bin/ripplediff`. Do not install into the project's own environment. Update an old copy with `pipx upgrade ripplediff` (or the venv's pip with `--upgrade`). The wheel holds a native executable (Linux, macOS, Windows) and needs neither Rust nor Node. Git must be installed.

## 2. Choose the commits

- A pull request or branch with a remote: `--base origin/main --head HEAD` (or the branch name).
- Local branches, or a repository without a remote: `--base main --head feature`.
- Two exact commits: `--base <sha> --head <sha> --comparison direct`.
- A GitHub pull request that is not checked out: `git fetch origin pull/<n>/head:pr-<n>`, then `--head pr-<n>`.

The default `--comparison merge-base` compares the head with the point where it left the base, as a pull request does. RippleDiff never fetches: if a ref is missing, fetch it first (`git fetch origin main`); in a shallow clone, deepen it until the merge-base exists (`git fetch --deepen=200`).

**Source root.** If the package lives under a folder that is not itself a package (typically `src/`: `src/<package>/__init__.py`), pass `--source-root src`. Check with `ls` before the first run. Without the flag RippleDiff renames the packages below such a folder when the repository's imports show their names (the output has a diagnostic `RD107`). If the symbols in the output still start with `src.` (`src.shop.pricing.total`), or a diagnostic `RD106` names the package, run again with the flag. Without it the package's own imports look like code outside the repository, callers are lost and more cases end UNKNOWN or rely on made-up stub values.

## 3. Run

Pick an output directory outside the repository and write its full path down: shell variables do not survive between tool calls, and you need the path in later steps and in the report.

```bash
ripplediff analyze --repo . --base main --head feature --explore --out /tmp/ripplediff-<repo>-<n>
```

- `--explore` generates inputs and runs the functions on both versions. Without it you get only the static part (changed symbols, callers, value flow) and no findings to check, so always pass it.
- `--out` must be a new or empty directory (or a previous RippleDiff report directory).
- Exit codes: `0` report written (the analysis may still be partial), `2` invalid input (bad ref, path or option: read the message), `3` analysis failure, `4` cannot write the report, `5` partial analysis with `--strict`, `130` stopped by Ctrl-C or a signal (temporary files removed). Exit 0 never means the change is safe.
- By default Explore runs the 100 functions nearest to the change and stops after the work of about 60 seconds of one core (a few seconds more or less, never over 120). When the output says that functions were left out (`exploration budget`), raise `--explore-functions` and `--explore-seconds` if those functions matter.
- Large repositories: limit the scope with `--symbol <module.function>`, and give the command a few minutes. Add `--no-html` when nobody will open `report.html` (it embeds a simulator: 8 MB for a small change, hundreds of MB for one that reaches much of a large repository).

The command prints the paths of the files it wrote:

| File | Use |
|---|---|
| `summary.md` | Short Markdown summary: changed symbols, callers, explored functions and their counts |
| `analysis.json` | Everything, machine-readable (`explorations[].cases[]` hold the inputs and both results) |
| `verify-prompt.md` | The findings and the code of both versions as a prompt for a second check (not written by 0.6.0 and older) |
| `report.html` | Interactive offline report for a person: call graph, value flow, cases, live re-runs |

## 4. Read the findings

```bash
python3 -I <directory of this SKILL.md>/scripts/findings.py /tmp/ripplediff-<repo>-<n>
```

It prints, in this order: unresolved calls if the analysis is partial; the changed symbols; the UNKNOWN share; **Likely errors in the new version** (a call that does not fit its function, a name or an attribute that nothing sets); **Findings** (each function whose cases differ, the most trusted first, with sample cases, their confidence and the input values tried); **Code outside the repository used differently** (which calls the versions make differently); **Not comparable** (cases where both versions returned values the evaluator could not compare); **New code, run alone** (new functions: what they return or raise on generated inputs; nothing to compare); **Explored without a difference** (with the values tried); the top UNKNOWN reasons; functions not run because the code they run is the same in both versions; **Not explored** (with reasons, and for a changed module or class body or a changed test what it changes: old and new values with the functions that read them, checks removed, added or given another expected value). `--json` prints the same, `--cases N` shows more samples. If `verify-prompt.md` exists, read it too: it has the same findings with the source of both versions of each function.

How to read a case:

- **Likely errors in the new version** come first when there are any: Python raises them whenever the line runs, whatever the input. Read the line and what it calls or names; they are rarely intended.
- `output changed`: both versions returned, with different values. `error changed`: one version raised and the other did not, or they raised different exceptions. `branch changed`: the versions took a different path. A case can count in more than one kind, so the counts of a function overlap.
- Inputs are printed as Python reprs: `qty=50` is the int 50, `name='x'` a string.
- `stubs` are values RippleDiff made up for calls it cannot simulate (code outside the repository, I/O, unmodeled libraries). A key like `?requests.get()#1.status_code == 200` is a yes/no answer it chose for a question about such a value. They are assumptions, not facts.
- `relies on code outside the repository` (`external: true`): the outcome holds only if the real outside code can behave like the stubs.
- `confidence` rates a changed output or error: `high` (no value was made up for outside code), `medium` (the change relies on such values), `low` (a made-up value of the wrong kind can cause it). Check high and medium first; a low one is often an error on an input no caller gives.
- `what differs` names the difference when both results print alike (an attribute, a value left in an argument or in a module-level name).
- **Code outside the repository used differently** is not a finding and not "no change": both versions ran to the end, but call outside code differently (`requests.get(url, timeout=5)` before, `timeout=9` after), so which results change cannot be known. It is often the only sign that the change alters what is sent to a service, a file or a database. Check each listed call against the purpose of the change.
- UNKNOWN cases are not findings: the evaluator could not finish them or could not compare the results, and they mean "not checked", never "no change". Look at the **Not comparable** ones: both versions returned something, and the results print differently.
- `same error`: both versions raise the same exception. When every case of a function does, the inputs were wrong for it and nothing was checked.
- `partial` analysis: something may hide part of this change (`completeness.reasons` says what: an unresolved call that uses the name of a changed function or of a caller, a call PyCG lost track of in a changed function, a changed file that could not be parsed, a changed value written to an attribute or item, which the flow does not follow further). The unresolved calls list gives file, line and function; calls through them are not followed, so read that code yourself. `completeness.flow` says how many of the functions the change concerns the value flow follows fully (`followed` of `functions`): one function left out of many is a small gap. Gaps elsewhere in the repository are in `completeness.notes` and do not make the analysis partial.

## 5. Check every finding against the code

Start with the likely errors: open each line at the after commit and look for the function, name or attribute it uses (`git grep -n <name> <after-sha>`). REAL when nothing defines it or the call does not fit. FALSE when something RippleDiff did not see sets it. Then for each function with a difference, take one or two sample cases of each kind and:

1. Read both versions: `git show <before-sha>:<path>` and `git show <after-sha>:<path>` (the SHAs are in the first line of the output; `git diff <before> <after> -- <path>` shows the change).
2. Trace the function by hand with the case's inputs and stub values, in both versions. Follow calls into changed callees.
3. Classify:
   - **REAL**: CPython would give the reported results.
   - **FALSE**: it would not. Typical causes: a stub value the real call can never return (a type or shape the outside code never produces), a package read as outside code because `--source-root` was not set, an input of a type real callers never pass, an evaluator bug. Say which.
   - **UNSURE**: the result depends on something you cannot see (outside code, runtime configuration).
4. For each REAL finding decide **intended** or **regression**. Find the purpose of the change first: the pull request title and description if there is one, otherwise the commit messages (`git log <before>..<after>`), plus changed tests and docstrings. A new exception for an input that used to work, a changed result for callers that were not updated, or a lost branch are regression candidates. Check how real callers call the function before calling it a bug: an input no caller can produce makes it low priority.

Then look at what the findings do not show:

- **Was the intended change exercised?** Compare the values tried with the changed conditions. If the change moves a boundary (`> 50`) and no tried value lies past it (51), RippleDiff did not test that part: say so, and check it by reading. **Changed lines no case ran** lists the changed statements none of the cases came to (reports of 1.0 and later): RippleDiff says nothing about those, so review each of them by reading. With `0 of N` the function's cases do not show the change at all, whatever they returned.
- **Changes nobody mentioned**: diff lines that the commit messages or the PR description do not explain (a new `.lower()` on a value sent outside). Report them with what they change.
- **New code**: for each exception a new function raises when run alone, decide whether a caller can pass that input (a bug) or the exception is the function's contract.
- **Changed values and tests**: for a changed constant or field, check that the functions listed as reading it still behave as intended with the new value. A changed test whose expected value changed together with a function it calls documents an intended change; a removed check, a removed `pytest.raises` or a new `skip` next to a changed function is a regression candidate hidden by the test change.
- **Unchecked functions**: those under Explored without a difference that are mostly UNKNOWN, and those under Not explored, with the reason. Review their diffs by reading them.

Do not run the project's code to check a finding unless the user asks you to and the repository is theirs; reading the code is the default. Never run code from a repository you do not trust.

## 6. Report

Keep it short. Use this shape:

```
RippleDiff <version>: <before short sha> → <after short sha>, <N> changed symbols, <M> functions explored, <K> cases (UNKNOWN <u>%, <e>% counting cases that rely on outside code).

Likely regressions
- module.func: <input> → before <result>, after <result>. <one line why it looks unintended>.

Intended changes
- module.func: <what changed, one line>. Confirmed by RippleDiff (<case>) / by reading only (no tried input reaches it).

Changes not mentioned in the PR or commits
- module.func: <what changed, what it affects>.

False results (RippleDiff)
- module.func: <why it is false, e.g. stub returns a dict that requests never returns>.

Not checked
- <functions not explored or mostly UNKNOWN, not comparable results, unresolved calls, with the main reason>.

Details: <out dir>/report.html (interactive), <out dir>/verify-prompt.md (for a second LLM check).
```

Leave out empty sections. Quote real inputs and results, not paraphrases. Do not claim the change is safe: say what was checked and what was not.

If a FALSE result is a RippleDiff bug (not a missing `--source-root` or an impossible stub), suggest reporting it at https://github.com/canyoupleasecreateanaccount/RippleDiff/issues with a minimal before/after example. Ask the user before sharing any of their code.
