# RippleDiff

**Status:** pre-release, milestone v0.1 (call impact). Research milestones R0 and R1 are complete. RippleDiff is the proposed name; package name pending maintainer approval. Licensed under [Apache-2.0](LICENSE).

Interactive Behavioral Diff for Pull Requests: trace direct and indirect Python callers, data dependencies and conditions across two Git commits. Explore before/after values with interactive inputs without deploying the target service. Rust core, local-first, no LLM, portable HTML. Future languages through adapters.

## How this project is built

RippleDiff is a vibe-coding project, and we say so openly. The design documents, fixtures, prototype and code are written largely with AI coding assistants, directed and reviewed by the maintainer. Nothing about this is hidden: commits made with an assistant carry a `Co-Authored-By` trailer.

This applies to how the tool is built, not to what it does. RippleDiff itself uses no LLM at runtime. Its results come from deterministic analysis and are checked against trusted fixtures and oracles, not taken on trust. Treat the code like any other young open-source project: read it, run the tests and report what is wrong.

## What works today (v0.1)

`ripplediff analyze` compares two commits of a local Git repository and writes `analysis.json`:

- reads both commits as immutable snapshots (no checkout, hooks or filters), in merge-base or direct mode;
- finds added, removed and modified modules, classes and functions; formatting-only edits are flagged, not counted;
- builds the call graph of each snapshot with [PyCG 2.0](https://github.com/vitsalis/PyCG), with source evidence for every call site and explicit unresolved calls;
- lists the direct and transitive callers of each changed symbol, with distance, resolution and one shortest path.

It never imports or runs the analyzed code. Data flow, simulation, the HTML report and the Markdown summary are later milestones (see the [roadmap](docs/ROADMAP.md)).

### Build and run

Needs Git and Rust 1.100 (pinned in `rust-toolchain.toml`, installed automatically by rustup).

```bash
cargo build --release
./target/release/ripplediff analyze --repo /path/to/repo --base origin/main --head HEAD
./target/release/ripplediff analyze --repo . --base a1b2c3 --head d4e5f6 --comparison direct --out ./report
```

Options: `--comparison merge-base|direct`, `--out <dir>` (default `ripplediff-report`; refuses directories with unrelated files), `--symbol <name>`, `--source-root <dir>` (for `src/` layouts), `--max-nodes <n>`.

Exit codes: `0` report written (the analysis may be partial, see `completeness`), `2` invalid input (repository, refs, missing merge-base, output directory), `3` analysis failure, `4` report write failure. A zero exit code is not a statement that the change is safe.

The output format is described by [`docs/schema/analysis.schema.json`](docs/schema/analysis.schema.json) (schema 0.1, unstable before 1.0). Node ids follow [ADR 0003](docs/adr/0003-stable-node-ids.md).

Try it on the checkout fixture:

```bash
fixtures/checkout/make_repo.sh /tmp/checkout-repo
./target/release/ripplediff analyze --repo /tmp/checkout-repo --base HEAD~1 --comparison direct --out /tmp/checkout-report
```

### Known limitations of v0.1

- Python only. Dynamic dispatch, `getattr`, dynamic imports and calls into code outside the snapshot appear as unresolved or external, never as guessed targets.
- `analysis.json` contains the full graph of both snapshots: about 18 MB for a 34k-line package. A focused subgraph is planned with the HTML report (v0.4).
- No data flow yet: a caller that ignores the changed function's return value is listed like any other caller (v0.2).

## Repository map

- [SDD](docs/SDD.md): V1 design baseline; [roadmap](docs/ROADMAP.md); [test plan](docs/TEST_PLAN.md); [open-source policy](docs/OPEN_SOURCE.md).
- [ADRs](docs/adr/): engine selection (0001), simulation runtime (0002, proposed), stable node ids (0003).
- Research: [reuse audit](research/REUSE.md), [R0 report](research/r0/REPORT.md) (static analysis engines), [R1 report](research/r1/REPORT.md) (simulation runtime).
- `fixtures/checkout`: synthetic fixture with a trusted oracle (`python fixtures/checkout/check_oracle.py`).
- `prototype/report.html`: hand-authored UI concept, not generated output.

Do not represent this repository as a released package or publish packages before the release gates in the roadmap are met.
