#!/usr/bin/env bash
# run.sh RIPPLEDIFF OUT "repository<TAB>commit<TAB>source_root<TAB>pilot"
#
# Analyze one pilot commit against its parent and keep a summary in
# OUT/res/<id>.json (and the full analysis.json, gzipped, in OUT/full/ for
# runs with findings or under 5 MB). A commit already summarized is
# skipped, so an interrupted run can be started again.
#
# The commit is fetched (depth 2) into a fresh directory under OUT/clones
# and never checked out or run: RippleDiff reads it from the object store.
#
#   xargs -a research/pilot-base/sample-500.tsv -d '\n' -P 4 -n 1 \
#     bash research/pilot-base/run.sh target/release/ripplediff /tmp/pilot
set -u
RD=$(realpath "$1"); P=$(realpath -m "$2"); line=$3
here=$(dirname "$(realpath "$0")")
IFS=$'\t' read -r repo sha root src <<<"$line"
[ "$repo" = repository ] && exit 0
id="${repo//\//__}-${sha:0:8}"
mkdir -p "$P/res" "$P/full" "$P/clones"
[ -f "$P/res/$id.json" ] && exit 0
dir=$P/clones/$id; rm -rf "$dir"; mkdir -p "$dir"
if ! { git -C "$dir" init -q && git -C "$dir" remote add origin "https://github.com/$repo.git" \
     && timeout 300 git -C "$dir" fetch -q --depth 2 origin "$sha"; } 2>"$dir.fetch.err"; then
  python3 -I -c 'import json,sys; json.dump({"repo":sys.argv[1],"sha":sys.argv[2],"src":sys.argv[3],"fetch_failed":True,"err":open(sys.argv[4]).read()[-300:]}, open(sys.argv[5],"w"))' \
    "$repo" "$sha" "$src" "$dir.fetch.err" "$P/res/$id.json"
  rm -rf "$dir" "$dir.fetch.err"; echo "$id fetch-failed"; exit 0
fi
rm -f "$dir.fetch.err"
out=$dir.out
t1=$(date +%s%N)
nice timeout -k 5 "${RD_TIMEOUT:-150}" "$RD" analyze --repo "$dir" --base "$sha^" --head "$sha" --comparison direct \
  --source-root "$root" --explore --explore-threads "${RD_THREADS:-1}" --no-html --out "$out" >"$out.log" 2>&1
rc=$?
t2=$(date +%s%N)
python3 -I "$here/extract.py" "$repo" "$sha" "$src" "$root" $rc $(( (t2-t1)/1000000 )) "$out" "$P/res/$id.json" "$P/full/$id.json.gz"
echo "$id rc=$rc"
rm -rf "$dir" "$out" "$out.log"
