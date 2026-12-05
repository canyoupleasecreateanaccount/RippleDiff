#!/usr/bin/env bash
# Run RippleDiff on the pilot's pull requests and keep one summary per run.
#
#   scripts/pilot/run.sh BINARY OUT_DIR [JOBS] [PICKS]
#
# PICKS (default scripts/pilot/picks.tsv) lists "repository<TAB>commit<TAB>
# changed lines<TAB>subject". Each repository is cloned shallowly into
# OUT_DIR/clones, analyzed commit by commit (`analyze --explore`, never
# executing its code), and summarized into OUT_DIR/results/*.json; the
# clone and the full output are removed afterwards. A finished run is not
# repeated, so the script can be restarted. Compare two result directories
# with scripts/pilot/check.py.
set -u
if [ $# -lt 2 ]; then
  echo "usage: $0 BINARY OUT_DIR [JOBS] [PICKS]" >&2
  exit 2
fi
here=$(cd "$(dirname "$0")" && pwd)
bin=$(realpath "$1")
out=$(mkdir -p "$2" && realpath "$2")
jobs=${3:-3}
picks=$(realpath "${4:-$here/picks.tsv}")
timeout_s=${PILOT_TIMEOUT:-150}
mkdir -p "$out/results" "$out/logs" "$out/clones"

one() {
  local repo=$1 name dir root sha lines subject res t0 rc ms
  name=${repo//\//__}
  dir=$out/clones/$name
  [ -f "$out/results/$name.done" ] && return 0
  rm -rf "$dir"
  if ! timeout 300 git clone -q --depth 400 --single-branch "https://github.com/$repo.git" "$dir" 2>"$out/logs/$name.clone"; then
    echo "$repo clone-failed" >>"$out/status.txt"
    touch "$out/results/$name.done"
    return 0
  fi
  # Source root: src/ with a package, else the repository root.
  root=.
  if [ -d "$dir/src" ] && find "$dir/src" -maxdepth 2 -name __init__.py | grep -q .; then root=src; fi
  while IFS=$'\t' read -r r sha lines subject; do
    [ "$r" = "$repo" ] || continue
    git -C "$dir" cat-file -e "$sha^" 2>/dev/null || continue
    res=$dir.out-${sha:0:8}
    rm -rf "$res"
    t0=$(date +%s%N)
    timeout -k 5 "$timeout_s" "$bin" analyze --repo "$dir" --base "$sha^" --head "$sha" \
      --comparison direct --source-root "$root" --explore --no-html --out "$res" \
      >"$out/logs/$name-${sha:0:8}.log" 2>&1
    rc=$?
    ms=$(( ($(date +%s%N) - t0) / 1000000 ))
    python3 -I "$here/summarize.py" "$res/analysis.json" "$repo" "$sha" "$lines" "$root" "$rc" "$ms" "$subject" \
      >"$out/results/$name-${sha:0:8}.json"
    echo "$repo ${sha:0:8} rc=$rc ms=$ms lines=$lines" >>"$out/status.txt"
    rm -rf "$res"
  done < <(grep -v '^#' "$picks")
  rm -rf "$dir"
  touch "$out/results/$name.done"
}
export -f one
export out bin picks here timeout_s

grep -v '^#' "$picks" | cut -f1 | uniq | xargs -P "$jobs" -I{} bash -c 'one "$@"' _ {}
