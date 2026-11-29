#!/usr/bin/env bash
# Build a throwaway Git repository from the checkout fixture: one commit
# with before/, one with after/. Prints the repository path and both SHAs.
# Usage: make_repo.sh [target-dir]   (default: a new temporary directory)
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
dest="${1:-$(mktemp -d)}"
mkdir -p "$dest"
if [ -n "$(ls -A "$dest")" ]; then echo "target not empty: $dest" >&2; exit 2; fi
export GIT_AUTHOR_NAME=fixture GIT_AUTHOR_EMAIL=fixture@example.invalid \
       GIT_COMMITTER_NAME=fixture GIT_COMMITTER_EMAIL=fixture@example.invalid \
       GIT_AUTHOR_DATE=2026-01-01T00:00:00Z GIT_COMMITTER_DATE=2026-01-01T00:00:00Z
g() { git -C "$dest" -c init.defaultBranch=main -c commit.gpgsign=false -c core.hooksPath=/dev/null "$@"; }
g init -q
cp -R "$here/before/." "$dest/"
g add -A && g commit -q -m before
base="$(g rev-parse HEAD)"
find "$dest" -mindepth 1 -maxdepth 1 ! -name .git -exec rm -rf {} +
cp -R "$here/after/." "$dest/"
g add -A && g commit -q -m after
head="$(g rev-parse HEAD)"
printf 'repo=%s\nbase=%s\nhead=%s\n' "$dest" "$base" "$head"
