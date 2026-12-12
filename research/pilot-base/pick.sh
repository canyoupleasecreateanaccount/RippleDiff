#!/usr/bin/env bash
# pick.sh <owner/repo>: (PICK_DIR=dir) shallow clone, pick 2 random commits of merged pull requests
# (8..900 changed Python lines outside tests/docs/examples), write repo<TAB>sha<TAB>root<TAB>p10k.
set -u
P=${PICK_DIR:?set PICK_DIR to a working directory}
mkdir -p "$P/clones" "$P/logs" "$P/picks"
repo=$1; name=${repo//\//__}; dir=$P/clones/$name
[ -f $P/picks/$name.tsv ] && exit 0
rm -rf "$dir"
if ! timeout 300 git clone -q --depth 250 --single-branch --no-tags "https://github.com/$repo.git" "$dir" 2>$P/logs/$name.clone; then
  : > $P/picks/$name.tsv; rm -rf "$dir"; echo "$repo clone-failed"; exit 0
fi
root=.
if [ -d "$dir/src" ] && find "$dir/src" -maxdepth 2 -name __init__.py | grep -q .; then root=src; fi
git -C "$dir" log --first-parent --format='@%H %s' --numstat -n 240 2>/dev/null | awk '
/^@/ { if (h!="") print n, h, s; h=substr($1,2); $1=""; s=$0; n=0; next }
NF==3 && $3 ~ /\.py$/ && $3 !~ /(^|\/)(tests?|testing|docs?|examples?|benchmarks?)\// && $3 !~ /(^|\/)test_[^\/]*\.py$|_test\.py$|conftest\.py$/ { n += $1 + $2 }
END { if (h!="") print n, h, s }' \
 | grep -viE "typing|type hint|mypy|lint|format|black|ruff|pre-commit|bump|release|version|changelog|docs?:|typo|deprecat|remove python|drop python|annotation|refactor|cleanup|rename" \
 | awk '$1>=8 && $1<=900' > $P/logs/$name.cands
seed() { yes "$name"; }
{ grep -E '\(#[0-9]+\)|Merge pull request' $P/logs/$name.cands || true; } > $P/logs/$name.prs
src=$P/logs/$name.prs; [ $(wc -l < $src) -ge 2 ] || src=$P/logs/$name.cands
: > $P/picks/$name.tmp
shuf --random-source=<(seed) "$src" | while read -r lines sha subject; do
  git -C "$dir" cat-file -e "$sha^" 2>/dev/null || continue
  printf '%s\t%s\t%s\tp10k\n' "$repo" "$sha" "$root" >> $P/picks/$name.tmp
  [ $(wc -l < $P/picks/$name.tmp) -ge 2 ] && break
done
mv $P/picks/$name.tmp $P/picks/$name.tsv
rm -rf "$dir" $P/logs/$name.clone
echo "$repo $(wc -l < $P/picks/$name.tsv)"
