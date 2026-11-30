# Contributing to RippleDiff

Thanks for helping. RippleDiff is young; small, focused pull requests with tests are the easiest to review.

## How the project is built

RippleDiff is developed openly with AI coding assistants under the maintainer's direction (see the README). Contributions of any origin are welcome on the same terms: you are responsible for what you submit, it must be your own work or compatible with the Apache-2.0 license, and it must come with tests that prove the behavior.

## Ground rules

- **The analyzed code is data.** Never import, run or install the code under analysis. Simulation evaluates the syntax tree with the bounded evaluator (ADR 0002); there is no host Python and no `eval`.
- **Evidence over guesses.** A reported relationship needs a source location or an explicit reason why it is unknown. Prefer `UNKNOWN` to an invented value or target.
- **Tests come with behavior.** A fixture or test should fail before your change and pass after it. Do not weaken or skip tests to get green.
- **Semantics are differential.** Any construct added to the simulation subset needs probes that compare it with CPython (`tests/cli.rs`, `evaluator_matches_cpython`).
- **Decisions go in ADRs.** Substantial trade-offs (new engines, schema changes, new capabilities) need an ADR in `docs/adr/`.
- **No private code.** Fixtures must be synthetic or explicitly licensed. Never commit company code, traces, tokens or reports of private repositories.

## Development setup

- Rust: the toolchain is pinned in `rust-toolchain.toml` (rustup installs it).
- Tests: `cargo test` (the browser test needs Node.js and Playwright with Chromium; it is skipped otherwise).
- Lint: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo clippy --lib --no-default-features -- -D warnings` (the wasm build).
- Report assets: after changing `frontend/`, `wasm/`, `src/simulation/` or the evaluator, run `scripts/build-report-assets.sh` (needs the `wasm32-unknown-unknown` target, Node.js and npm) and commit `assets/report/`. CI checks they are up to date.
- Licenses: `cargo deny check licenses` (configuration in `deny.toml`).

## Pull requests

- Describe the behavior change and how it is tested.
- Keep public output changes visible: update `docs/schema/*.json` and the schema version for `analysis.json` changes.
- Note any new dependency with its license; it must be on the `deny.toml` allowlist.
