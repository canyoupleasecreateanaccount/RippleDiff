# What programs can rely on

RippleDiff follows [semantic versioning](https://semver.org) from 1.0. This page lists what that covers: a script, a CI job or an agent that uses only what is listed here keeps working with every 1.x version.

| | Stays through 1.x | May change in a minor version |
|---|---|---|
| Command line | Commands, options, what they mean and their short defaults ([below](#command-line)) | New commands and options; the time and memory a run takes |
| Exit codes | The codes and their meaning ([below](#exit-codes)) | New codes for new options only |
| `analysis.json` | Every field of [schema 1.0](schema/analysis.schema.json), its type and meaning ([below](#analysisjson)) | New optional fields, new diagnostic codes |
| Scenario files | Every file that is valid under the [scenario schema](schema/scenario.schema.json) | New kinds of values and new optional fields |
| Files written | `analysis.json`, `summary.md`, `verify-prompt.md` and `report.html` in the output directory | New files |
| Results | | **What the analysis finds.** A new version follows more code, tries other inputs and fixes wrong results, so counts, cases, notes and `completeness` differ between versions |

Not covered, and free to change at any time: the wording of messages, reasons and notes, the text printed to the terminal, the layout of `summary.md`, `verify-prompt.md` and `report.html`, the order of cases, the form of node ids (`h:call:...`, stable within one report only) and the Rust crate, which is not published as a library.

The same version gives the same result for the same two commits, on any machine and with any number of threads. The exception is a run in which Explore takes more than twice `--explore-seconds`: the functions it did not come to are listed with that reason. `--explore-seconds 0` rules this out.

## Command line

`ripplediff analyze`:

| Option | Default | Meaning |
|---|---|---|
| `--base <ref>` | required | The old version |
| `--head <ref>` | `HEAD` | The new version |
| `--patch <file>` | | A patch applied to `--base` in memory, instead of `--head` |
| `--comparison merge-base\|direct` | `merge-base` | Compare head with the merge base (what a pull request adds) or with `--base` itself |
| `--repo <dir>` | `.` | The repository |
| `--source-root <dir>` | `.` | The directory Python imports resolve from |
| `--out <dir>` | `ripplediff-report` | Where the files go; a directory with other files in it is refused |
| `--symbol <name>` | | Report only this changed symbol |
| `--scenario <file>` | | Run a scenario in both versions; repeatable |
| `--explore` | off | Make up inputs for the functions near the change and run both versions on them |
| `--explore-cases <n>` | 64 | Cases for one function |
| `--explore-functions <n>` | 100 | Functions explored |
| `--explore-seconds <n>` | 60 | Work for all of them: about that of so many seconds of one core, the same on every machine; it ends after twice the time at the latest; 0 for no limit |
| `--explore-threads <n>` | cores, at most 4 | Threads |
| `--graph scope\|full` | `scope` | How much of the call graph the files keep |
| `--max-nodes <n>` | 100000 | Where a traversal of callers stops |
| `--no-html` | off | Do not write `report.html` |
| `--artifact-url <url>` | | A link for `summary.md` |
| `--strict` | off | Exit with 5 when the analysis is partial |
| `--pycg-cap <n>\|auto` | `auto` | Objects PyCG keeps for one value |
| `--cache-dir <dir>` | | Keep call graphs here between runs |

`ripplediff scenario-template` takes `--repo`, `--base`, `--head`, `--comparison`, `--source-root` and `--out` with the same meaning, and `--entry <name>`, the function to write a scenario for.

A default that is a limit (`64`, `100`, `60`, `auto`) can be raised in a minor version; give the option to keep it.

`--strict` looks at `completeness` only, never at what was found: a difference is what a pull request is for, and which one is a mistake is a question for a person. A job that wants to stop on some of them reads `explorations[].cases[]` in `analysis.json`, where every changed output or error has a `confidence`. Cases of `low` confidence are written to every file and listed after the others: in the set checked by hand ([`research/findings-check`](../research/findings-check/README.md)) 39% of the functions that had only such cases did change, against 100% for `high`.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | The files were written. This does not say that the change is safe, or that the analysis is complete: see `completeness` |
| 2 | Invalid input: an unknown option or ref, a repository or file that cannot be read, an invalid scenario |
| 3 | The analysis failed |
| 4 | The files could not be written |
| 5 | With `--strict`: the files were written and the analysis is partial |
| 130 | Stopped by Ctrl-C or a termination signal |

Findings do not change the exit code, whatever their confidence: a changed output is what most changes are for. `--strict` is about `completeness` only. A job that wants to fail on findings reads them from `analysis.json`:

```sh
jq -e '[.explorations[].cases[] | select(.confidence == "high")] | length == 0' ripplediff-report/analysis.json
```

## analysis.json

`schema_version` is `1.0`. The number after the dot goes up when a field is added; a program should ignore fields it does not know, and treat an unknown value of `code`, `kind` or `status` as "other". A field is only removed, renamed or given another type in 2.0.

Where to look:

| Question | Field |
|---|---|
| What changed | `changed_symbols`, `call_changes`, `config_changes` |
| Who is affected | `impacts` (callers; a `path` of more than ten calls ends at a caller whose own `path` goes on), `value_impacts` (where changed values go), `change_sets` |
| Does the new version break by itself | `likely_errors` (a call that does not fit, a name or an attribute that nothing sets) |
| Does it behave differently | `explorations[].cases[]` and `counts`, `scenario_runs` |
| How far to trust a difference | `confidence` and `confidence_reason` of a case |
| Did the cases run the change at all | `explorations[].changed_lines` |
| What may be missing | `completeness`, `diagnostics` |
| Secrets the change adds | `secrets` (never the value) |

## Diagnostic codes

A code keeps its meaning. A diagnostic of severity `warning` may make the analysis partial; `completeness.reasons` says when it does.

| Code | Severity | Meaning |
|---|---|---|
| RD001 | warning | A file was left out when the commit was read (too large, a link, not readable) |
| RD002 | info | A directory of installed packages in the repository (`site-packages`, `node_modules`, a virtual environment) is not analyzed |
| RD101 | warning | A Python file is not valid UTF-8 and was skipped |
| RD102 | warning | A Python file has a syntax error and was skipped |
| RD103 | warning | A Python file is nested deeper than 200 levels and was skipped |
| RD105 | warning | Imports are written from above the source root and lead nowhere; the message names the `--source-root` to use |
| RD106 | warning | Two directories hold a module of the same name, so some imports lead nowhere |
| RD107 | info | Directories below the source root whose modules get the names the code imports them by |
| RD201 | info | A function is defined more than once in one scope |
| RD301 | warning | A warning of PyCG, which computes the call graph |
| RD302 | warning | A call PyCG reports could not be found in the source |
| RD303 | warning | PyCG failed: the calls of one version are not known |
| RD304 | info | PyCG kept fewer objects for one value, as the code base is large |
| RD401 | info | The value flow of a function is not fully modeled; the message says why |
| RD402 | info | Value-flow detail was left out for functions far from the change |
| RD501 | info | Explore's limits left functions out |
| RD601 | warning or info | The change adds what may be a secret |
| RD602 | info | A configuration file was not compared, or not every change is listed |
| RD603 | info | A changed file was not scanned for secrets and configuration |

## Scenario files

A scenario names a function (`entry`), its `inputs` and the results of calls outside the analyzed code (`stubs`); see the [schema](schema/scenario.schema.json) and [SIMULATION.md](SIMULATION.md#scenario-values) for the values. `scenario-template` writes a skeleton.

## Supported versions

The newest 1.x release gets fixes; there are no fixes for older ones, since updating within 1.x breaks nothing listed here. A vulnerability is fixed in the newest release as well ([SECURITY.md](../SECURITY.md)).

A result that is wrong is a bug: RippleDiff says one version returns something that Python would not return. [Open an issue](https://github.com/canyoupleasecreateanaccount/RippleDiff/issues/new/choose) with the two versions of the function and the case from the report. A case that is `UNKNOWN`, or a function that is not explored, is a known limit ([BACKLOG.md](BACKLOG.md)); an issue with an example still helps to decide what comes next.
