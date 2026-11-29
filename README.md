# RippleDiff — V1 design baseline

**Status:** open-source product specification, runnable synthetic oracle and hand-authored UI concept; not a working analyzer. RippleDiff is the proposed name; package name pending maintainer approval. Licensed under [Apache-2.0](LICENSE). The maintainer will create a public GitHub repository from day one.

Interactive Behavioral Diff for Pull Requests: trace direct and indirect Python callers, data dependencies and conditions across two Git commits. Explore before/after values with interactive inputs without deploying the target service. Rust core, local-first, no LLM, portable HTML. Future languages through adapters.

## Start here

1. Read the [SDD](docs/SDD.md), the V1 design baseline.
2. Read [reuse audit](research/REUSE.md), [roadmap](docs/ROADMAP.md), [test plan](docs/TEST_PLAN.md) and [open-source release policy](docs/OPEN_SOURCE.md).
3. Open `prototype/report.html` locally for a manually authored UI demonstration.
4. Run `python fixtures/checkout/check_oracle.py` (trusted synthetic code only).
5. Start with R0 (see [SDD §20](docs/SDD.md) and the [roadmap](docs/ROADMAP.md)); stop for review before expanding scope.

No Rust analyzer or published package exists in this bundle. Candidate upstream engines are not yet benchmarked; the prototype has not been browser E2E-tested in this revision. Before the first public commit, approve the project license and review the bundle for private material and third-party obligations. Public development is welcome after this check; do not represent the kit as a released package or publish packages before release gates are met.
