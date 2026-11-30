## What changes

## How it is tested
<!-- A test that fails before and passes after. For simulation semantics, CPython differential probes. -->

## Checklist
- [ ] `cargo fmt --check`, `cargo clippy` (default and `--no-default-features`) and `cargo test` pass
- [ ] Schema files updated if `analysis.json` or scenario files change
- [ ] `scripts/build-report-assets.sh` run if the frontend, wasm or evaluator changed
- [ ] New dependencies are on the `deny.toml` allowlist
- [ ] No private code, tokens or reports
