#!/usr/bin/env bash
# search.sh: Python repositories by star bucket, pushed recently, not forks or archived -> raw.tsv
cd "${PICK_DIR:?set PICK_DIR to a working directory}"
for b in 30..40 41..50 51..60 61..75 76..90 91..110 111..130 131..160 161..200 201..250 251..320 321..400 401..520 521..700 701..1000 1001..1500 1501..2500 2501..5000 5001..20000 20001..500000; do
  for page in 1 2 3 4 5 6 7 8 9 10; do
    out=$(gh api -X GET search/repositories -f q="language:python stars:$b pushed:>2025-06-01 fork:false archived:false" -f per_page=100 -f page=$page \
      --jq '.items[] | [.full_name, .stargazers_count, .size, (.topics|join(","))] | @tsv' 2>err.txt)
    n=$(printf '%s' "$out" | grep -c . )
    printf '%s\n' "$out" | grep . >> raw.tsv
    echo "$b page $page: $n" >> search.log
    sleep 2.2
    [ "$n" -lt 100 ] && break
  done
done
echo done >> search.log
