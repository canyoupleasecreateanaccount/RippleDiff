# Releasing

Only the maintainer releases ([OPEN_SOURCE.md](OPEN_SOURCE.md)). The
release workflow builds and smoke-tests everything on every run; it uploads
to PyPI only when started with `publish: true` and after a maintainer
approves the `pypi` environment.

## One-time setup

1. **PyPI project and trusted publisher.** On pypi.org, add a pending
   trusted publisher for the project `ripplediff`: owner
   `canyoupleasecreateanaccount`, repository `RippleDiff`, workflow
   `release.yml`, environment `pypi`. No API token is stored anywhere: the
   workflow proves its identity with GitHub's OIDC token.
2. **GitHub environment.** In the repository settings, create the
   environment `pypi` with the maintainer as a required reviewer, limited
   to the release branch or tags.
3. Optionally do the same on test.pypi.org for a dry run (change the
   publish step to `uv publish --publish-url https://test.pypi.org/legacy/`).

## Each release

1. Make sure CI is green on the commit to release (format, clippy, tests
   including the browser test, cargo-deny, asset freshness).
2. Set the version in `Cargo.toml` (drop `-dev`, for example `0.5.0`);
   maturin takes the wheel version from it. Run `cargo build` so
   `Cargo.lock` and `wasm/Cargo.lock` follow, and rebuild the report assets
   (`scripts/build-report-assets.sh`).
3. Move the `Unreleased` section of `CHANGELOG.md` under the version and
   date; update the status line in `README.md`.
4. Commit, tag `vX.Y.Z` and push the tag.
5. Run **Actions → Release build** on the tag with `publish` unchecked;
   check the wheels of every platform and the sdist (artifacts of the run).
6. Run it again with `publish` checked and approve the `pypi` environment.
7. Check `pip install ripplediff==X.Y.Z` in a clean environment and
   `ripplediff --version`; create a GitHub release from the tag with the
   changelog section.
8. Set the next development version (`X.Y+1.0-dev`).

## Before the first release

- Name: `ripplediff` is free on PyPI and TestPyPI (checked 2026-12-01);
  approve it ([NAMING.md](NAMING.md)).
- The README is the PyPI project description: its links are absolute so
  they work there.
- The wheel is a platform wheel with the `ripplediff` executable
  (`bindings = "bin"`), LICENSE, NOTICE and a CycloneDX SBOM; it works with
  any Python 3.9+, which only installs it.
