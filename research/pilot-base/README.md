# Pilot commit base

10,548 commits of merged pull requests in 5,491 public Python repositories,
for regression runs of RippleDiff: each commit is analyzed against its parent
with `--explore` and the results of two builds are compared. Only repository
names and commit ids are kept here, no code.

| File | What it holds |
|---|---|
| `commits.tsv` | every commit: `repository`, `commit`, `source_root` (`.` or `src`), `pilot` (where it came from, below) |
| `sample-500.tsv` | a fixed sample of 500 commits, one per repository: the first 500 repositories ordered by the SHA-256 of `repository/commit` |
| `run.sh` | analyze one commit with a given build, keep a summary (`res/<id>.json`) |
| `extract.py` | the summary `run.sh` keeps |
| `compare.py` | Markdown tables comparing runs: status, UNKNOWN share, findings, time; `--groups` per pilot, `--partial` what made reports partial |
| `search.sh`, `pick.sh` | how the `p10k` commits were found |

## Where the commits come from

| `pilot` | Commits | How they were picked |
|---|---|---|
| `pilot4`, `pilot5`, `pilot6`, `p7` | 3,291 | the fourth to seventh pilots (`docs/PILOT.md`): 2 or 3 commits of merged pull requests per repository |
| `fastapi-ml` | 200 | the FastAPI and ML pilot (`docs/PILOT.md`) |
| `p10k` | 7,057 | repositories found by `search.sh` (GitHub search: language Python, 20 star ranges from 30 to 500,000, pushed after 2025-06-01, not forks or archived: 19,413 found), 4,200 of them picked at random among those not in the earlier pilots; `pick.sh` clones the last 250 commits of each and picks 2 at random among the first-parent commits that change 8 to 900 lines of Python outside tests, docs, examples and benchmarks, preferring pull request merges and leaving out commits whose subject names typing, linting, formatting, a release, a version, docs or a refactoring |

The first 3,491 are the commits of the earlier full reruns (`docs/PILOT.md`).

## Running

```sh
cargo build --release
xargs -a research/pilot-base/sample-500.tsv -d '\n' -P 4 -n 1 \
  bash research/pilot-base/run.sh target/release/ripplediff /tmp/pilot-new
python3 research/pilot-base/compare.py old=/tmp/pilot-old/res new=/tmp/pilot-new/res --groups --partial
```

`run.sh` fetches each commit with its parent (depth 2) into a new directory
and analyzes it there with a 600-second limit (`RD_TIMEOUT`; it was 150
seconds before the final rerun for 0.9.0) and one Explore thread
(`RD_THREADS`), since four commits run at once. The analyzed code is
never run or installed; Python here only reads the reports, with `-I`. A
commit already summarized is skipped, so an interrupted run can be started
again.

Rounds on the same commits can skip the fetch and the call graph:
`RD_CLONES=DIR` keeps each fetched commit in `DIR` and uses it again in the
next round (a depth-2 fetch takes tens of megabytes for most projects), and
`RD_CACHE=DIR` passes `--cache-dir DIR`, which keeps the call graph of each
commit's Python files. The rest of the static phase and the exploration
depend on the build, so they run again. Both grow with the number of
commits: on 747 commits the call graphs took about 5.8 GB (1 MB for the
median commit, up to 133 MB for one), so check the free space first.
