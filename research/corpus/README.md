# The corpus for 1.0.0: 10,000 merged pull requests in 20 fields

What it is for and what the runs on it have to show is written down in
[`TODO.md`](../../TODO.md). The [first base](../pilot-base/README.md)
follows what is popular on GitHub; this one has a quota for each field of
Python, so that a field with few stars is measured too.

| File | What it does |
|---|---|
| [`fields.py`](fields.py) | The fields: quota, GitHub topics to search, packages that show a repository belongs there |
| [`search.py`](search.py) | Lists the repositories of every topic, in three ranges of stars |
| [`pick.py`](pick.py) | For one repository: the merged pull requests that can go in, and what its dependency files say |
| [`decide.py`](decide.py) | The field of a repository, by its dependency files; its GitHub topics decide only between close ones, or where the files name nothing |
| [`choose.py`](choose.py) | One part of the corpus, spread over size of the change, size of the repository, year, annotations, `asyncio` and layout |
| [`part1.tsv`](part1.tsv) | The first part: 2,000 pull requests of 1,592 repositories, 115 of them known regressions |
| [`part1-findings.tsv`](part1-findings.tsv) | 100 findings of the first run of part 1, five per field, checked by hand |
| [`part2-findings.tsv`](part2-findings.tsv) | 100 findings of the run of part 2, five per field, checked by hand |
| [`part3-findings.tsv`](part3-findings.tsv) | 100 findings of the run of part 3, five per field, checked by hand |
| [`part2.tsv`](part2.tsv) | The second part: 1,750 repositories, 98 known regressions |
| [`part3.tsv`](part3.tsv) | The third part: 1,776 repositories, 129 known regressions |
| [`part4.tsv`](part4.tsv) | The fourth part: 1,814 repositories, 101 known regressions |
| [`held-out.tsv`](held-out.tsv) | The held-out part: 1,787 repositories, 97 known regressions |
| [`report.py`](report.py) | The numbers of one part by field, against the goals in `TODO.md` |
| [`later.py`](later.py) | For each known regression: the functions the later commit had to repair |
| [`known.py`](known.py) | What the reports say about these functions |
| [`known-findings.tsv`](known-findings.tsv) | The 443 known regressions of parts 1 to 4: how each was found, what its report says, and the notes of the hand check |

```bash
python3 search.py found.tsv                   # needs `gh`, can be stopped and started again
cut -f3 found.tsv | sort -u | xargs -P 8 -n 1 sh -c 'python3 -I pick.py "$1" picks' _
python3 choose.py picks found.tsv 1 part1.tsv # parts 1 to 4, and 0 for the held-out one
```

In all: 10,000 pull requests of 8,719 repositories. A third of them change
up to 40 lines, a third up to 150 and a third more; 5,500 are in
repositories of up to 35 Python files, 3,800 of up to 350, 700 larger;
half of the changed code has annotations, a quarter `asyncio`; each year
from 2019 has at least 880. The field of 7,700 comes from their dependency
files, of 2,300 from GitHub topics alone.

Of 100 fields checked by hand (5 per field, picked at random), by topics,
description of the packages and dependencies, 89 are right. Two are LLM
projects counted as machine learning, nine belong elsewhere: a deployment
tool that depends on scraping packages, a chat bot with a desktop window,
a web application counted as a database project by its driver. A field's
numbers therefore hold for "what looks like this field to its
dependency files", not to a person.

Rules:

- **A pull request** counts when the default branch has it as a merge or a
  squashed commit that names its number, it is from 2019 or later, and it
  changes 8 to 900 lines of Python outside tests, docs, examples and
  generated code. One that only changes comments, docstrings, annotations
  or formatting does not count: both versions are parsed and compared.
- **A repository** counts when it is not in the first base, under this name
  or another one (`pick.py` looks for the commits of the first base in its
  history, `choose.py` compares the names). It gives at most two
  pull requests. Of several with the same first commit one is taken.
- **The parts** are fixed by the hash of the repository's name: a fifth is
  held out and run once, for the release, the others are run one after
  another. What is learned from one part is never about a repository of
  another, and the held-out part does not depend on when the search ends.
- **Known regressions** are pull requests that a later commit reverts or
  names as the cause of a bug. `pick.py` looks for them; what broke is
  written down by hand.

Nothing of the repositories is installed or run, and their history is
fetched without files, except for those of the few pull requests looked at.
Titles, dependency files and commit messages stay on the machine that
collects them: only names, commit ids, fields, notes and counts are kept
here.

## Part 1, first numbers

Run before anyone looked at the repositories, with the code of commit
0ea6153 (0.9.0 and the first changes for 1.0), 600 s per run, three runs at
once on four cores with builds next to them. A number in bold misses its
goal in `TODO.md`.

| Field | Runs | Finished, % | Complete, % | Cases | UNKNOWN, % | Changed statements run, % | With findings, % | Half within, s | 90% within, s |
|---|---|---|---|---|---|---|---|---|---|
| web | 180 | 100.0 | 93.3 | 184,818 | 4.3 | 32.3 | 35.0 | 3.4 | **62.3** |
| ml | 140 | 100.0 | 84.3 | 167,263 | 4.9 | 22.8 | 25.0 | **10.1** | **86.7** |
| llm | 120 | 99.2 | 84.0 | 146,641 | 4.4 | 28.5 | 37.8 | **16.6** | **100.9** |
| data-eng | 120 | 99.2 | 90.8 | 97,864 | 4.5 | 18.7 | 33.6 | 2.9 | **64.6** |
| science | 120 | 99.2 | 80.7 | 170,481 | 8.1 | 17.8 | 24.4 | **12.5** | **92.4** |
| cloud | 120 | 100.0 | 81.7 | 141,387 | 4.0 | 32.6 | 30.0 | **10.6** | **67.2** |
| dev-tools | 120 | 100.0 | 88.3 | 105,490 | 7.7 | 28.5 | 32.5 | 6.5 | **61.5** |
| database | 100 | 100.0 | 87.0 | 124,137 | 6.8 | 45.0 | 27.0 | 8.5 | **73.3** |
| network | 100 | 100.0 | 91.0 | 121,153 | 7.8 | 39.6 | 24.0 | 6.3 | 55.1 |
| library | 100 | 100.0 | 94.0 | 73,141 | 7.7 | 29.2 | 21.0 | 2.8 | 32.8 |
| data-analysis | 90 | 100.0 | 92.2 | 83,407 | 3.2 | 38.2 | 30.0 | 4.7 | 52.3 |
| security | 89 | 100.0 | 84.3 | 77,359 | 5.0 | 53.1 | 37.1 | 5.6 | **69.2** |
| iot | 80 | 100.0 | 91.2 | 92,553 | 5.7 | 35.3 | 38.8 | 6.8 | **83.8** |
| media | 80 | 100.0 | 81.2 | 82,415 | 3.4 | 25.5 | 35.0 | **12.3** | **107.4** |
| ui-games | 80 | 100.0 | 76.2 | 89,757 | 6.1 | 24.8 | 45.0 | **28.5** | **111.8** |
| finance | 80 | 100.0 | 83.8 | 105,694 | 7.4 | 28.8 | 28.8 | **11.9** | **99.8** |
| bots | 70 | 100.0 | 94.3 | 61,151 | 10.4 | 39.1 | 25.7 | 6.6 | **63.9** |
| scraping | 70 | 100.0 | 95.7 | 69,629 | 4.8 | 50.8 | 31.4 | 8.1 | 57.3 |
| maps | 70 | 100.0 | 91.4 | 77,330 | 3.8 | 37.7 | 32.9 | 5.6 | **74.2** |
| documents | 70 | 100.0 | 87.1 | 79,570 | 3.8 | 35.2 | 24.3 | **11.5** | **92.0** |
| **All** | 1,999 | 99.8 | 87.6 | 2,151,240 | 5.6 | 30.6 | 30.9 | 7.8 | **69.8** |

Three of the 1,999 runs did not finish: pandera and OpenFermion-FQE took
more than 600 s, and on kortny the run ended with exit code 2. All three
causes are fixed. Two more (vmlx, TRACE-Forensic-Toolkit) were stopped for
lack of memory next to other runs and finished alone. "Changed statements
run" counts every changed statement of a function, those of functions that
Explore does not run too.

Of 100 changed cases of high or medium confidence, five per field, 88 are
real changes of the commit. Nine are errors of the simulation and three
rest on made-up values that no caller gives; ten of the twelve causes are
fixed since. `label`, `certainty` and `note` of `part1-findings.tsv` mean
what they mean in [`findings-check`](../findings-check/README.md).

## Part 2, first numbers

Run with the fixes made from part 1: the first 1,147 pull requests with
the code of commit df528d1, the other 853 with that of b16a520, which has
fixes for causes of UNKNOWN found in the first 1,147. 600 s per run, three
runs at once on four cores.

| Field | Runs | Finished, % | Complete, % | Cases | UNKNOWN, % | Changed statements run, % | With findings, % | Half within, s | 90% within, s |
|---|---|---|---|---|---|---|---|---|---|
| web | 180 | 100.0 | 84.4 | 158,083 | 6.3 | 37.6 | 33.9 | 3.6 | 50.5 |
| ml | 140 | 100.0 | 87.9 | 178,474 | 5.5 | 23.6 | 24.3 | **11.3** | **67.6** |
| llm | 120 | 100.0 | 80.8 | 159,481 | 6.3 | 22.5 | 37.5 | **11.5** | **85.0** |
| data-eng | 120 | 99.2 | 88.2 | 97,852 | 6.3 | 42.8 | 25.2 | 2.7 | 57.9 |
| science | 120 | 99.2 | 84.9 | 164,579 | 9.6 | 29.9 | 33.6 | **19.6** | **75.3** |
| cloud | 120 | 100.0 | 89.2 | 141,980 | 2.9 | 36.3 | 35.0 | 8.3 | **70.6** |
| dev-tools | 120 | 99.2 | 92.4 | 139,914 | 8.6 | 30.9 | 30.3 | 8.9 | **63.0** |
| database | 100 | 100.0 | 88.0 | 127,259 | 4.7 | 35.5 | 34.0 | 7.5 | **66.6** |
| network | 100 | 100.0 | 86.0 | 120,092 | 5.2 | 24.0 | 29.0 | **10.0** | **66.6** |
| library | 100 | 100.0 | 95.0 | 74,257 | 9.8 | 32.9 | 35.0 | 3.4 | **61.0** |
| data-analysis | 90 | **98.9** | 89.9 | 84,121 | 6.6 | 48.6 | 29.2 | 4.9 | **72.2** |
| security | 90 | 100.0 | 86.7 | 90,697 | 7.1 | 42.9 | 30.0 | 7.9 | **92.8** |
| iot | 80 | 100.0 | 96.2 | 87,363 | 3.5 | 43.8 | 41.2 | 5.7 | 57.0 |
| media | 80 | 100.0 | 90.0 | 82,864 | 5.9 | 26.9 | 31.2 | 6.6 | 54.5 |
| ui-games | 80 | **97.5** | 83.3 | 74,692 | 6.8 | 28.2 | 29.5 | **23.2** | **96.5** |
| finance | 80 | 100.0 | 90.0 | 89,478 | 5.2 | 16.6 | 28.8 | 7.9 | **69.9** |
| bots | 70 | 100.0 | 85.7 | 57,115 | 6.5 | 49.0 | 24.3 | 4.0 | **69.4** |
| scraping | 70 | 100.0 | 92.9 | 53,736 | 2.4 | 39.3 | 25.7 | 3.1 | **61.5** |
| maps | 70 | 100.0 | 87.1 | 70,889 | 3.7 | 47.1 | 27.1 | 6.8 | **70.2** |
| documents | 70 | 100.0 | 85.7 | 75,695 | 3.6 | 28.7 | 40.0 | 4.2 | **94.9** |
| **All** | 2,000 | 99.7 | 88.0 | 2,128,621 | 6.0 | 31.4 | 31.3 | 6.5 | **66.6** |

Six runs did not finish: four were stopped for lack of memory
(blueking-dbm, CDMW-Full twice, diff-diff) and two took more than 600 s
(sysmlpy, Drivora; both take under 180 s since). In every field at least
80% of the reports are complete and at most 10% of the cases are UNKNOWN.
What misses its goal is the time of the slowest tenth of the runs.

Of 100 other changed cases of high or medium confidence, five per field
([`part2-findings.tsv`](part2-findings.tsv)), 95 are real changes of the
commit. Three are errors of the simulation, fixed since, and two rest on
made-up values that no caller gives.

## Part 3, first numbers

Run with the fixes made from parts 1 and 2 (the code of commit 6906dbf),
600 s per run, three runs at once on four cores with builds next to them.

| Field | Runs | Finished, % | Complete, % | Cases | UNKNOWN, % | Changed statements run, % | With findings, % | Half within, s | 90% within, s |
|---|---|---|---|---|---|---|---|---|---|
| web | 180 | 100.0 | 85.6 | 223,285 | 5.1 | 22.5 | 28.3 | 5.3 | **88.6** |
| ml | 140 | 100.0 | 83.6 | 179,278 | 6.3 | 41.3 | 27.9 | **12.7** | **88.4** |
| llm | 120 | 100.0 | 85.0 | 181,796 | 2.4 | 25.0 | 35.8 | **11.1** | **98.2** |
| data-eng | 120 | 100.0 | 88.3 | 118,946 | 2.3 | 48.2 | 30.8 | 4.2 | **73.9** |
| science | 120 | 99.2 | 83.2 | 169,645 | 4.2 | 44.7 | 26.1 | **13.3** | **68.0** |
| cloud | 120 | 100.0 | 83.3 | 128,491 | 3.0 | 36.8 | 35.8 | 6.7 | **120.4** |
| dev-tools | 120 | 99.2 | 91.6 | 104,079 | 5.2 | 25.6 | 33.6 | 5.8 | 59.7 |
| database | 100 | 100.0 | 92.0 | 90,187 | 5.1 | 26.1 | 34.0 | 4.8 | **66.5** |
| network | 100 | 100.0 | 84.0 | 126,562 | 5.7 | 26.4 | 34.0 | 5.9 | **63.5** |
| library | 100 | **98.0** | 98.0 | 76,211 | 2.8 | 30.2 | 30.6 | 2.6 | 40.2 |
| data-analysis | 90 | 100.0 | 92.2 | 99,530 | 3.7 | 34.3 | 24.4 | 6.6 | 51.0 |
| security | 90 | 100.0 | 95.6 | 67,940 | 3.4 | 50.0 | 27.8 | 5.0 | 37.7 |
| iot | 80 | 100.0 | 95.0 | 76,683 | 2.7 | 43.9 | 36.2 | 5.1 | 42.7 |
| media | 80 | 100.0 | 92.5 | 84,399 | 5.3 | 41.1 | 28.8 | 7.1 | **60.9** |
| ui-games | 80 | 100.0 | 92.5 | 76,035 | 4.6 | 39.9 | 41.2 | **10.5** | **86.5** |
| finance | 80 | 100.0 | 88.8 | 90,366 | 4.1 | 22.9 | 33.8 | **11.7** | **98.3** |
| bots | 70 | 100.0 | 92.9 | 68,827 | 5.4 | 43.0 | 32.9 | 4.1 | 54.3 |
| scraping | 70 | **98.6** | 94.2 | 65,430 | 2.7 | 28.4 | 40.6 | 4.6 | 59.5 |
| maps | 70 | 100.0 | 92.9 | 84,178 | 6.1 | 38.9 | 28.6 | 8.4 | **63.5** |
| documents | 70 | 100.0 | 88.6 | 79,313 | 2.7 | 37.4 | 27.1 | 6.7 | **85.6** |
| **All** | 2,000 | 99.8 | 89.2 | 2,191,181 | 4.2 | 32.6 | 31.6 | 6.6 | **69.8** |

Five runs did not finish: graphix and tldw_chatbook were stopped for lack
of memory, pyTermTk and pyTooling (twice) took more than 600 s or all
memory. Three of the four causes are fixed: graphix takes 82 s, pyTermTk
66 s, and tldw_chatbook (63 MB of Python) stays within 12 GB. On pyTooling
the call graph itself needs that much; `--pycg-cap 300` makes it 20 s.
Six more were stopped for lack of memory next to other runs or could not be
fetched, and finished alone.

Of 100 other changed cases of high or medium confidence, five per field
([`part3-findings.tsv`](part3-findings.tsv)), 98 are real changes of the
commit. The other two are errors of the simulation, fixed since. Over the
three parts 281 of 300 are real (94%): 88, 95 and 98 of 100.

## Known regressions

443 pull requests of parts 1 to 4 were later reverted (253) or named by a
later commit as the cause of what it repairs (179); for 11 `later.py` did
not find that commit again. It takes from the commit the functions that it
changes; `known.py` looks what the report of the pull request says about
them.

Not each of them is a bug. All 81 that a later commit names and that share a
changed function with it were read by hand
([`known-findings.tsv`](known-findings.tsv)): 62 broke something, 19 did
not (a later feature, a tidying, a refactoring that names the pull request).
With the reverts that makes 315 regressions:

| What the report says | Reverted | Named and checked | All |
|---|---|---|---|
| **Error**: only the new version fails, or a likely error in it | 46 | 9 | 55 (17%) |
| **Result**: another result, state or way through the function | 76 | 12 | 88 (28%) |
| **Outside**: code outside the repository is used differently | 61 | 14 | 75 (24%) |
| **Elsewhere**: one of these, but only in another function | 19 | 18 | 37 (12%) |
| Every case the same | 8 | 4 | 12 (4%) |
| No case could be compared | 1 | 2 | 3 (1%) |
| No case of the function | 6 | 0 | 6 (2%) |
| New functions only: nothing to compare with | 18 | 2 | 20 (6%) |
| No function changed by both commits | 13 | 0 | 13 (4%) |
| The run did not finish | 5 | 1 | 6 (2%) |
| **All** | 253 | 62 | 315 |

Of the 276 that finished and have a function to compare, the repaired
function itself is named in 218 (**79%**): 84% of the reverted and 59% of the
others. 37 more (13%) are named in another function only, 21 (8%) not at
all. By part it is 83%, 75%, 80% and 78%: parts 1 to 3, which were studied
for fixes, do no better than part 4, which has not been run as a whole yet.

That the function is named does not mean that the case shown is the bug: a
revert takes back everything the pull request changed, and a report lists
what is different, not what is wrong.

What kept the others:

- the changed line is not reached by any case, because of a condition on
  outside values or on state that other code sets;
- the parameters changed so much that no input fits both versions, or the
  function is new and runs alone;
- what broke is not compared: log messages and warnings, `print`, the text
  of an error, time and memory;
- classes that are not run: a metaclass of the library's own,
  `__getattribute__`;
- the repair is in another place than the fault (a caller, a setting, a new
  check), so the function named and the function repaired differ.

Each run had 600 s and 12 GB, the 16 with the most Python alone on the
machine: 436 of the 443 finish (98.4%). Five take more than 600 s (72 to
148 MB of Python: airflow, sentry twice, xtm-one, ouroboros), two need more
memory (xtm-one with 138 MB, azure-sdk-for-python with 591 MB).

## Time of a run on a quiet machine

The times in the tables above are measured with three runs at once and
builds next to them. 150 pull requests of part 4, taken at random and run
one at a time on the same four cores with the code of commit 36534cd: all
finish, half within 2.1 s, 90% within 22 s, and the slowest take 180, 110,
74, 62 and 42 s. That meets the goal of 10 s and 60 s.
