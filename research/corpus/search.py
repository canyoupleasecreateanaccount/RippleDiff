"""search.py OUT.tsv: Python repositories by the topics of fields.py.

One line per hit: field, topic, repository, stars, size (KB), last push,
topics. Three star ranges per topic, up to three pages each, no forks, last
push in 2019 or later. A search already done (OUT.tsv.done) is skipped, so
an interrupted search can go on. GitHub allows 30 searches a minute.
"""
import json
import os
import subprocess
import sys
import time

from fields import FIELDS

out = sys.argv[1]
done = set(open(out + ".done").read().split("\n")) if os.path.exists(out + ".done") else set()
RANGES = ["5..30", "31..200", ">200"]


def search(q, page):
    for wait in (5, 20, 60, 60):
        r = subprocess.run(
            ["gh", "api", "-X", "GET", "search/repositories", "-f", "q=" + q, "-f", "per_page=100", "-f", f"page={page}"],
            capture_output=True, text=True)
        if r.returncode == 0:
            return json.loads(r.stdout)["items"]
        time.sleep(wait)
    print("failed", q, page, r.stderr[-200:], flush=True)
    return None


with open(out, "a") as f, open(out + ".done", "a") as d:
    # Topic by topic over all fields, so that a stopped search has some of each.
    topics = {k: v[2].split() for k, v in FIELDS.items()}
    for i in range(max(map(len, topics.values()))):
        for field, ts in topics.items():
            if i >= len(ts):
                continue
            for stars in RANGES:
                key = f"{field} {ts[i]} {stars}"
                if key in done:
                    continue
                n = 0
                for page in (1, 2, 3):
                    items = search(f"language:python topic:{ts[i]} stars:{stars} pushed:>2019-01-01 fork:false", page)
                    time.sleep(2.1)
                    if items is None:
                        break
                    for x in items:
                        f.write("\t".join([field, ts[i], x["full_name"], str(x["stargazers_count"]), str(x["size"]),
                                           x["pushed_at"][:10], ",".join(x["topics"])]) + "\n")
                    n += len(items)
                    if len(items) < 100:
                        break
                f.flush()
                d.write(key + "\n")
                d.flush()
                print(key, n, flush=True)
