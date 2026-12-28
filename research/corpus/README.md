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
| [`part2.tsv`](part2.tsv) | The second part: 1,750 repositories, 98 known regressions |
| [`part3.tsv`](part3.tsv) | The third part: 1,776 repositories, 129 known regressions |
| [`part4.tsv`](part4.tsv) | The fourth part: 1,814 repositories, 101 known regressions |
| [`held-out.tsv`](held-out.tsv) | The held-out part: 1,787 repositories, 97 known regressions |
| [`report.py`](report.py) | The numbers of one part by field, against the goals in `TODO.md` |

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
