# RippleDiff — V1 design baseline

**Status:** open-source product specification, runnable synthetic oracle and hand-authored UI concept; not a working analyzer. RippleDiff is the proposed name; package name pending maintainer approval. Licensed under [Apache-2.0](LICENSE).

Interactive Behavioral Diff for Pull Requests: trace direct and indirect Python callers, data dependencies and conditions across two Git commits. Explore before/after values with interactive inputs without deploying the target service. Rust core, local-first, no LLM, portable HTML. Future languages through adapters.

## How this project is built

RippleDiff is a vibe-coding project, and we say so openly. The design documents, fixtures, prototype and code are written largely with AI coding assistants, directed and reviewed by the maintainer. Nothing about this is hidden: commits made with an assistant carry a `Co-Authored-By` trailer.

This applies to how the tool is built, not to what it does. RippleDiff itself uses no LLM at runtime. Its results come from deterministic analysis and are checked against trusted fixtures and oracles, not taken on trust. Treat the code like any other young open-source project: read it, run the tests and report what is wrong.

## Start here

1. Read the [SDD](docs/SDD.md), the V1 design baseline.
2. Read [reuse audit](research/REUSE.md), [roadmap](docs/ROADMAP.md), [test plan](docs/TEST_PLAN.md) and [open-source release policy](docs/OPEN_SOURCE.md).
3. Open `prototype/report.html` locally for a manually authored UI demonstration.
4. Run `python fixtures/checkout/check_oracle.py` (trusted synthetic code only).
5. Start with R0 (see [SDD §20](docs/SDD.md) and the [roadmap](docs/ROADMAP.md)); stop for review before expanding scope.

No Rust analyzer or published package exists yet. Candidate upstream engines are not yet benchmarked, and the prototype has not been browser E2E-tested. Do not represent this repository as a released package or publish packages before the release gates in the [roadmap](docs/ROADMAP.md) are met.
