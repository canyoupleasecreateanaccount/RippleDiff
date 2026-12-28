"""choose.py PICKS FOUND.tsv PART OUT.tsv: the pull requests of one part of
the corpus, out of what `pick.py` found.

Part 0 is held out for the release; 1 to 4 are run one after another. The
hash of its name puts a repository into a part, so nothing learned from one
part is about a repository of another, and a part does not change when more
repositories are found. Each part has a fifth of the quota of every field.

In a field, a third of the pull requests change 8 to 40 lines, a third 41 to
150, a third 151 to 900. Among those of one size the next one is the one
that is rarest so far by year, by size of the repository, and by whether the
code is annotated, asynchronous, in `src/`, or one of several packages. At
most two come from one repository, and copies of a repository (the same
first commit) count as one.
"""
import glob
import hashlib
import json
import os
import sys
from collections import Counter, defaultdict

from decide import field
from fields import FIELDS

PARTS = 5
PER_REPOSITORY = 2
# Of a quota, at most this share are known regressions.
REGRESSIONS = 0.12
SIZES = ((40, "8-40"), (150, "41-150"), (900, "151-900"))
FILES = ((35, "up to 35 files"), (350, "up to 350 files"), (10**9, "larger"))


def number(text):
    return int(hashlib.sha256(text.encode()).hexdigest()[:12], 16)


def part(repo):
    return number(repo.lower()) % PARTS


def quota(name, of_part):
    """A fifth of the quota; what is left over goes to the first parts."""
    total = FIELDS[name][0]
    return total // PARTS + ((of_part - 1) % PARTS < total % PARTS)


def of(limits, n):
    return next(name for limit, name in limits if n <= limit)


def topics_of(path):
    """The GitHub topics of every repository `search.py` found."""
    with open(path) as lines:
        rows = (line.rstrip("\n").split("\t") for line in lines)
        return {row[2]: row[-1].split(",") for row in rows}


def candidates(picks, topics):
    """What `pick.py` found, without the repositories of the first base."""
    here = os.path.dirname(os.path.abspath(__file__))
    with open(os.path.join(here, "../pilot-base/commits.tsv")) as lines:
        first = {line.split("\t")[0].lower() for line in lines}
    out = []
    for path in sorted(glob.glob(os.path.join(picks, "*.json"))):
        try:
            with open(path) as f:
                d = json.load(f)
        except ValueError:  # being written
            continue
        if not d.get("prs") or d["repo"].lower() in first:
            continue
        name, by = field(d["dependencies"], d["marks"], topics.get(d["repo"], []))
        out.append({**d, "field": name, "by": by})
    return out


def without_copies(repos):
    """One repository per first commit: the one with the longest history."""
    best = {}
    for d in repos:
        root = tuple(sorted(d["root"]))[:1]
        at = best.get(root)
        if at is None or (d["commits"], d["repo"]) > (at["commits"], at["repo"]):
            best[root] = d
    return [d for d in repos if best[tuple(sorted(d["root"]))[:1]] is d]


def traits(d, pr):
    return (
        ("year", pr["year"]), ("files", of(FILES, d["python_files"])), ("typed", pr["typed"]),
        ("async", pr["async"]), ("src", d["src"]), ("several packages", d["packages"] > 1))


def choose(repos, wanted):
    """At most `wanted` of the pull requests of `repos`, spread evenly."""
    pool = defaultdict(list)
    for d in repos:
        for pr in d["prs"]:
            pool[of(SIZES, pr["lines"])].append((d, pr))
    for rows in pool.values():
        rows.sort(key=lambda row: number(row[0]["repo"] + row[1]["sha"]))
    taken, used, seen, sizes, known = [], Counter(), Counter(), Counter(), 0
    while len(taken) < wanted:
        open_sizes = [s for _, s in SIZES if any(used[d["repo"]] < PER_REPOSITORY for d, _ in pool[s])]
        if not open_sizes:
            break
        size = min(open_sizes, key=lambda s: sizes[s])
        rows = [row for row in pool[size] if used[row[0]["repo"]] < PER_REPOSITORY]
        # Known regressions first, up to their share; one per repository
        # before a second one.
        few = known < REGRESSIONS * wanted

        def rank(row):
            d, pr = row
            return (not (few and "blamed" in pr), used[d["repo"]], sum(seen[t] for t in traits(d, pr)))

        row = min(rows, key=rank)
        pool[size].remove(row)
        d, pr = row
        taken.append(row)
        used[d["repo"]] += 1
        sizes[size] += 1
        known += "blamed" in pr
        seen.update(traits(d, pr))
    return taken


def main():
    picks, found, at, out = sys.argv[1:5]
    at = int(at)
    topics = topics_of(found)
    repos = without_copies(candidates(picks, topics))
    short, rows = {}, []
    for name in FIELDS:
        mine = [d for d in repos if d["field"] == name and part(d["repo"]) == at]
        taken = choose(mine, quota(name, at))
        if len(taken) < quota(name, at):
            short[name] = quota(name, at) - len(taken)
        for d, pr in taken:
            rows.append((
                d["repo"], pr["sha"], ".", name, at, pr["pr"], pr["year"], pr["lines"], of(FILES, d["python_files"]),
                "typed" if pr["typed"] else "-", "async" if pr["async"] else "-", "src" if d["src"] else "-",
                "several" if d["packages"] > 1 else "-", "regression" if "blamed" in pr else "-", d["by"]))
    with open(out, "w") as f:
        f.write("repository\tcommit\troot\tfield\tpart\tpull request\tyear\tlines\tsize\ttyped\tasync\tlayout\tpackages\tknown\tdecided by\n")
        for row in rows:
            f.write("\t".join(map(str, row)) + "\n")
    print(f"part {at}: {len(rows)} pull requests of {len({r[0] for r in rows})} repositories, "
          f"{sum(r[13] == 'regression' for r in rows)} known regressions; short: {short or 'none'}")


if __name__ == "__main__":
    main()
