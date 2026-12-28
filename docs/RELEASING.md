# Releasing

Only the maintainer releases ([OPEN_SOURCE.md](OPEN_SOURCE.md)). Pushing a
tag `vX.Y.Z` to `main` starts the release workflow
(`.github/workflows/release.yml`): it checks that the tag matches the
version in `Cargo.toml`, builds wheels for Linux (x86_64, aarch64), macOS
(x86_64, arm64) and Windows plus an sdist, smoke-tests every wheel,
publishes to PyPI and creates the GitHub release with the changelog section
and the files. If the `pypi` environment requires a reviewer, the upload
waits for that approval. Started by hand (Actions → Release → Run
workflow), the workflow only builds, unless `publish` is checked; a run
that publishes must be started on the version tag (choose the tag under
"Use workflow from"), and passes the same checks as a pushed tag: the tag
equals the version in `Cargo.toml` and its commit is on `main`.

Before the upload the workflow records a build provenance attestation for
every wheel and the sdist: a signed statement that the file was built by
this workflow from the tagged commit. Anyone can check a downloaded file:

```bash
gh attestation verify ripplediff-*.whl --repo canyoupleasecreateanaccount/RippleDiff
```

## One-time setup

1. **PyPI project and trusted publisher.** On pypi.org, add a pending
   trusted publisher for the project `ripplediff`: owner
   `canyoupleasecreateanaccount`, repository `RippleDiff`, workflow
   `release.yml`, environment `pypi`. No API token is stored anywhere: the
   workflow proves its identity with GitHub's OIDC token.
2. **GitHub environment.** In the repository settings, create the
   environment `pypi`. Add the maintainer as a required reviewer to confirm
   each upload, or leave it without reviewers for fully automatic releases;
   limit it to tags `v*`.
3. Optionally do the same on test.pypi.org for a dry run (change the
   publish step to `uv publish --publish-url https://test.pypi.org/legacy/`).

## Each release

1. On `main`, with CI green: set the version in `Cargo.toml` (for example
   `0.6.0`), run `cargo build` (updates `Cargo.lock`), `cd wasm && cargo
   update -p ripplediff`, and `scripts/build-report-assets.sh`.
2. Give the changelog section the version as its heading (`## 0.6.0`),
   and update the pinned version in `examples/ci/`. Merge this into `main`.
3. Tag and push:

   ```bash
   git tag v0.6.0 && git push origin v0.6.0
   ```

   Or on the website: Releases → Draft a new release → tag `v0.6.0`
   (create it on publish), target `main` → Publish release. The workflow
   attaches the distributions to that release.

4. Approve the `pypi` environment when GitHub asks (if reviewers are set).
5. Check `pip install ripplediff==0.6.0` and `ripplediff --version`.
6. The first change after the release starts a new `## Unreleased`
   changelog section; the version in `Cargo.toml` changes with the next
   release.

A failed run can be rerun from the Actions page; PyPI never accepts the
same version twice, so a published version is fixed by releasing the next
one.

## Which number the next version gets

[INTERFACE.md](INTERFACE.md) says what programs can rely on through 1.x.

- **Patch** (`1.0.1`): fixes only. The schemas do not change.
- **Minor** (`1.1.0`): new options, diagnostics or optional fields. A
  schema that got fields gets the new number in `schema_version`, and
  its file is copied to `docs/schema/1.1/` in the release change.
  `tests/interface.rs` compares the schemas with `docs/schema/1.0/`, which
  is never edited: that is what 1.0 promised.
- **Major** (`2.0.0`): anything that INTERFACE.md does not allow.

## The package

- Name: `ripplediff`, approved 2026-12-01 ([NAMING.md](NAMING.md)); on
  PyPI since 0.5.0.
- The README is the PyPI project description: its links are absolute so
  they work there.
- The wheel is a platform wheel with the `ripplediff` executable
  (`bindings = "bin"`), LICENSE, NOTICE and a CycloneDX SBOM; it works with
  any Python 3.9+, which only installs it.
