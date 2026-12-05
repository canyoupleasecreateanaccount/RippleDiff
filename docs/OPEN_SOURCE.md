# Open-source and release policy

The maintainer intends RippleDiff to be open source and usable by anyone, including commercial users. No account or paid LLM/API is required by V1. The project is licensed under Apache-2.0 (approved by the maintainer, see `LICENSE`); the copyright holder is Yurii Abramenko (see `NOTICE`); release authority rests with the maintainer, who publishes releases to PyPI (from 0.5.0). The license does not grant rights to third-party code.

The repository is public from day one. Every change must be checked for private material before it is committed, and applicable third-party attribution requirements must be satisfied. Do not wait until v1.0 to establish a license and contribution terms. Package publication and stable release are separate decisions.

Before any public release:

- Confirm project name availability and conflicts on PyPI, crates.io and GitHub; approve the name and license explicitly.
- Add LICENSE, required NOTICE and third-party notices after determining actual dependencies and obligations. Record exact versions, source URLs, SPDX identifiers, modifications and license text/attribution when required. Do not assume a permissive license from a README alone.
- Review Rust, npm, WASM, bundled frontend assets, fonts and any copied examples. Add cargo-deny and frontend audit/SBOM checks using an approved allowlist. Document and approve exceptions. Commercial editions of candidates are not default dependencies.
- Add CONTRIBUTING.md, SECURITY.md (private reporting route approved by maintainer), CODE_OF_CONDUCT.md, CHANGELOG.md, issue/PR templates, user installation and privacy docs. Use English for public technical docs unless maintainer requests otherwise.
- Ship wheels via Maturin bin bindings and standalone archives only for tested platforms; pin releases, verify checksums and supply build provenance where supported. Publication runs only from a version tag pushed by the maintainer (docs/RELEASING.md).
- Public fixtures must be synthetic or explicitly licensed and approved. No company/private code, traces, screenshots, tokens or production reports.
- Document the actual limitations of static resolution and the supported simulation subset; never market the product as proof of absence of regressions. Record unsupported status honestly.

Proposed initial maintenance rules: small scoped PRs, mandatory independent tests for changed behavior, no silent test weakening, versioned public schema, ADRs for substantial trade-offs. Final contribution and governance rules require maintainer approval.
