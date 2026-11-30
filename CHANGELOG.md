# Changelog

All notable changes are listed here. Versions before 1.0 are development milestones; nothing has been published to a package registry yet.

## Unreleased (0.5.0-dev)

- `summary.md`: compact Markdown with one section per change set and small sanitized Mermaid diagrams, for pull request comments and CI job summaries; `--artifact-url` links the report.
- `--strict`: exit code 5 when the analysis is partial (reports are still written).
- CI examples for GitHub Actions and Jenkins (`examples/ci/`); repository CI and a manual release build workflow (no publishing).
- Python wheels with Maturin (`bindings = "bin"`), with LICENSE, NOTICE and a CycloneDX SBOM.
- Reproducible report assets without local paths.
- Copyright holder recorded in NOTICE and package metadata: Yurii Abramenko.
- Open-source files: CONTRIBUTING, SECURITY, CODE_OF_CONDUCT, NOTICE, issue and pull request templates, `deny.toml`.

## 0.4.0-dev

- Offline interactive `report.html` with in-browser simulation (WebAssembly), Before/Compare/After graph, inspector, scenario editor, sweep and case filters; independent change sets with an overview page and one page per set.

## 0.3.0-dev

- Scenario simulation (`--scenario`, `scenario-template`) with paired before/after comparison.

## 0.2.0-dev

- Value and control flow, per-caller value impact, snapshot alignment and call changes.

## 0.1.0-dev

- `ripplediff analyze`: immutable Git snapshots, changed symbols, PyCG call graph with evidence, direct and transitive callers, `analysis.json`.
