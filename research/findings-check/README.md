# Findings checked by hand

How often is a case whose output or error changed a real change of the
commit? This directory holds 120 such findings checked by hand against
the source, and the script that measures a build against them.

## The sample

The full rerun with the changes since 0.7.0 (docs/PILOT.md, "Full rerun
with the changes since 0.7.0") found changed outputs or errors in 773
functions of 436 runs. 120 runs were picked at random among the 436
(`random.Random(20261214)`), and one function at random in each. For each,
the first two changed cases were read against both versions of the code.

`labels.tsv` has one row per function:

| Column | |
|---|---|
| `id` | Number in the sample |
| `repository`, `commit`, `source_root` | The run, as `research/pilot-base/run.sh` takes it |
| `entry` | The function Explore called |
| `label` | See below |
| `certainty` | 3 sure, 2 likely, 1 a guess |
| `note` | What changes, and why the label |
| `location` | File and line of the change |

Labels:

| Label | Meaning | Count |
|---|---|---:|
| `REAL` | The commit changes what the function returns or raises for these inputs, and real callers can pass such inputs | 88 |
| `BUG` | As `REAL`, and the new behaviour is a bug the commit adds | 2 |
| `ARTIFACT` | The versions do differ for these inputs, but only for made-up values real callers do not pass (a number where the code needs text, a stub result of the wrong kind) | 21 |
| `WRONG` | The simulation differs from CPython: the versions behave the same when run | 9 |

A finding is real when it is `REAL` or `BUG` (90 of 120).

## Confidence

The rules for `confidence` (docs/SIMULATION.md, "Confidence of a
finding") come from these labels. Applied to the 120 findings as the
rerun reported them, by the best confidence of a function's cases:

| Confidence | Findings | Real |
|---|---:|---:|
| high | 33 | 33 (100%) |
| medium | 56 | 45 (80%) |
| low | 31 | 12 (39%) |

## Measuring a build

Run the build on the 120 commits and pass the output directory to the
script:

```sh
tail -n +2 research/findings-check/labels.tsv \
  | awk -F'\t' '{print $2 "\t" $3 "\t" $4 "\tcheck"}' \
  | xargs -d '\n' -P 4 -n 1 bash research/pilot-base/run.sh target/release/ripplediff /tmp/check
python3 research/findings-check/precision.py /tmp/check
```

It prints, for each label, how many functions still have a changed
output or error that is not unknown, and the share of real findings by
the best confidence of each function's cases. A nested function that a
build explores through the function returning it (dm-haiku's
`wrapped_init_fn`, through `add_state_to_init_fn`) is looked up there. A fix of the evaluator
should keep `REAL` and `BUG` and lose `ARTIFACT` and `WRONG`. The labels
describe the cases as that rerun reported them: when a build reports
other cases for a function, read them again (docs/PILOT.md, "Precision of
findings", has the results of the builds after 0.8.0 and for 0.9.0).
