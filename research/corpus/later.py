"""later.py "repository<TAB>commit" OUT: the later commit that names a pull
request as the cause of something broken.

For a known regression of the corpus (see README.md): reads the history of
the repository without files, finds the first later commit that reverts the
pull request or blames it (as pick.py does), fetches that commit into
OUT/clones and writes OUT/<id>.json with the functions of the pull request's
version that both change. Nothing of the repository is run.

    xargs -a LIST -d '\\n' -P 4 -I{} python3 -I research/corpus/later.py {} OUT
"""
import ast
import json
import os
import re
import resource
import shutil
import subprocess
import sys
import warnings

repo, sha = sys.argv[1].split("\t")[:2]
out = os.path.abspath(sys.argv[2])
name = f"{repo.replace('/', '__')}-{sha[:8]}"
target = os.path.join(out, name + ".json")
work = os.path.join(out, "clones", name)
warnings.simplefilter("ignore")
ENV = dict(os.environ, GIT_TERMINAL_PROMPT="0")
MAX_LOG = 8000

# As in pick.py.
PR = re.compile(r"\(#(\d+)\)\s*$|^Merge pull request #(\d+)|\(pull request #(\d+)\)")
BLAME = re.compile(
    r"(?:regress\w*|broken?|broke|introduc\w+|caus\w+|bug)\b[^.\n]{0,60}?\b(?:by|in|from|since|with|after)\s+"
    r"(?:PR\s*|pull request\s*|commit\s*|https://github\.com/[\w./-]+/(?:pull|commit)/)?(?:#?(\d{1,6})\b(?![.\d]))?([0-9a-f]{7,40}\b)?", re.I)
REVERT = re.compile(r"This reverts commit ([0-9a-f]{40})")
HUNK = re.compile(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@", re.M)


def finish(**what):
    shutil.rmtree(work, ignore_errors=True)
    with open(target + ".tmp", "w") as f:
        json.dump({"repo": repo, "sha": sha, **what}, f)
    os.replace(target + ".tmp", target)
    print(name, what.get("failed") or what["how"], flush=True)
    sys.exit(0)


def git(*args, timeout=200):
    r = subprocess.run(["git", "-C", work, *args], capture_output=True, timeout=timeout, env=ENV)
    if r.returncode:
        raise RuntimeError(r.stderr.decode(errors="replace")[-200:])
    return r.stdout.decode(errors="replace")


def later():
    """The commit that names `sha`, and how."""
    log = git("log", "--first-parent", f"-n{MAX_LOG}", "--format=%H%x1f%s%x1f%b%x1e")
    commits = [c.strip("\n").split("\x1f") for c in log.split("\x1e") if c.strip()]
    commits = [c for c in commits if len(c) == 3]
    numbers = {}
    for c, subject, _ in commits:
        if m := PR.search(subject):
            numbers.setdefault(c, int(next(g for g in m.groups() if g)))
    number, found = numbers.get(sha), None
    for c, subject, body in commits:  # the newest first: the last kept is the earliest
        if c == sha:
            break
        text = subject + "\n" + body
        if sha in REVERT.findall(text):
            found = (c, "revert")
            continue
        for m in BLAME.finditer(text):
            by_number = m.group(1) and int(m.group(1)) == number != numbers.get(c)
            by_id = m.group(2) and not m.group(2).isdigit() and sha.startswith(m.group(2))
            if number and by_number or by_id:
                found = (c, "blamed")
    return found


def functions(text):
    """(name, first line, last line) of the functions, inner ones too."""
    found = []

    def walk(node, around):
        for n in ast.iter_child_nodes(node):
            if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
                inner = around + [n.name]
                if not isinstance(n, ast.ClassDef):
                    first = min([n.lineno, *(d.lineno for d in n.decorator_list)])
                    found.append((".".join(inner), first, n.end_lineno))
                walk(n, inner)
            else:
                walk(n, around)

    try:
        walk(ast.parse(text), [])
    except (SyntaxError, ValueError, RecursionError, MemoryError):
        pass
    return found


def touched(commit, side):
    """{path: (functions the commit changes, whether it changes other lines)}
    of the version before it (`side` 0) or its own (1)."""
    found = {}
    paths = git("diff", "--name-only", "--no-renames", commit + "^", commit, "--", "*.py").splitlines()
    for path in paths:
        try:
            text = git("show", f"{commit}{'' if side else '^'}:{path}")
        except RuntimeError:
            continue
        lines = set()
        for h in HUNK.finditer(git("diff", "-U0", "--no-renames", commit + "^", commit, "--", path)):
            start, count = int(h.group(1 + 2 * side)), h.group(2 + 2 * side)
            count = 1 if count is None else int(count)
            # Lines only the other side has stand between two lines.
            lines.update(range(start, start + count) if count else (start, start + 1))
        of = functions(text)
        named, rest = set(), set(lines)
        for name, first, last in of:
            own = {n for n in lines if first <= n <= last}
            for _, a, b in of:
                if first < a and b <= last:
                    own -= set(range(a, b + 1))
            if own:
                named.add(name)
            rest -= set(range(first, last + 1))
        found[path] = (sorted(named), bool(rest))
    return found


def main():
    resource.setrlimit(resource.RLIMIT_AS, (4 << 30, 4 << 30))
    sys.setrecursionlimit(3000)
    if os.path.exists(target):
        return
    shutil.rmtree(work, ignore_errors=True)
    os.makedirs(os.path.dirname(work), exist_ok=True)
    try:
        r = subprocess.run(
            ["git", "clone", "-q", "--bare", "--filter=tree:0", "--single-branch", "--no-tags",
             f"https://github.com/{repo}.git", work], capture_output=True, timeout=300, env=ENV)
        if r.returncode:
            finish(failed="clone failed")
        found = later()
        if not found:
            finish(failed="no later commit names it")
        by, how = found
        git("fetch", "-q", "--depth=2", "--filter=blob:none", "origin", sha, by)
        ours, theirs = touched(sha, 1), touched(by, 0)
        both = {p: sorted(set(ours[p][0]) & set(theirs[p][0])) for p in ours if p in theirs}
        finish(by=by, how=how, functions={p: f for p, f in both.items() if f},
               files=sorted(both), changed={p: f for p, (f, _) in ours.items()},
               later={p: f for p, (f, _) in theirs.items()},
               outside=sorted(p for p in both if ours[p][1] and theirs[p][1]))
    except subprocess.TimeoutExpired:
        finish(failed="timeout")
    except RuntimeError as e:
        finish(failed="git: " + str(e)[-120:])


main()
