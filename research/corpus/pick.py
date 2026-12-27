"""pick.py REPOSITORY OUT: the merged pull requests of one repository that
can go into the corpus, with what `choose.py` needs to pick among them.

Writes OUT/<owner>__<name>.json (skipped if it is there). The history is
fetched without any file, then only the files a few pull requests change
and the dependency files. Nothing is checked out, installed or run: the
Python files are parsed to see whether the code itself changed.

A pull request counts when it is on the default branch as a merge or a
squashed commit that names its number, changes 8 to 900 lines of Python
outside tests, docs, examples and generated code, and changes code, not
only comments, docstrings, annotations or formatting.
"""
import ast
import collections
import json
import os
import random
import re
import resource
import shutil
import subprocess
import sys
import warnings

repo, out = sys.argv[1], os.path.abspath(sys.argv[2])
here = os.path.dirname(os.path.abspath(__file__))
name = repo.replace("/", "__")
target = os.path.join(out, name + ".json")
work = os.path.join(out, "clones", name)
warnings.simplefilter("ignore")
ENV = dict(os.environ, GIT_TERMINAL_PROMPT="0")
MAX_LOG = 8000
TRIED = 16  # pull requests looked at
KEPT = 6  # pull requests written

PR = re.compile(r"\(#(\d+)\)\s*$|^Merge pull request #(\d+)|\(pull request #(\d+)\)")
NOT_CODE = re.compile(
    r"typing|type hint|mypy|pyright|lint|format|black|ruff|isort|flake8|pre-commit|bump|release|version|changelog"
    r"|docs?\b|readme|typo|deprecat|(remove|drop) (support|python)|annotation|refactor|clean ?up|rename|translation"
    r"|dependabot|renovate|deps|weblate|copyright|license|^\[?bot\]?|CI\b", re.I)
SKIP = re.compile(
    r"(^|/)(tests?|testing|docs?|examples?|samples?|benchmarks?|migrations|vendor|vendored|_vendor|third_party|node_modules|site-packages)/"
    r"|(^|/)(test_[^/]*|[^/]*_test|conftest|setup|_version|versioneer|conf)\.py$|_pb2(_grpc)?\.py$")
DEPENDENCIES = re.compile(
    r"(^|/)(requirements[^/]*\.(txt|in)|[^/]*requirements\.txt|requirements/[^/]*\.txt|pyproject\.toml|setup\.py|setup\.cfg|Pipfile"
    r"|environment\.ya?ml|manifest\.json|package\.xml|conanfile\.py|meta\.ya?ml|tox\.ini)$")
# A later commit that names an earlier pull request or commit as the cause.
BLAME = re.compile(
    r"(?:regress\w*|broken?|broke|introduc\w+|caus\w+|bug)\b[^.\n]{0,60}?\b(?:by|in|from|since|with|after)\s+"
    r"(?:PR\s*|pull request\s*|commit\s*|https://github\.com/[\w./-]+/(?:pull|commit)/)?(?:#?(\d{1,6})\b(?![.\d]))?([0-9a-f]{7,40}\b)?", re.I)
REVERT = re.compile(r"This reverts commit ([0-9a-f]{40})")


def finish(**what):
    shutil.rmtree(work, ignore_errors=True)
    tmp = target + ".tmp"
    with open(tmp, "w") as f:
        json.dump({"repo": repo, **what}, f)
    os.replace(tmp, target)
    print(repo, what.get("rejected") or len(what["prs"]), flush=True)
    sys.exit(0)


def git(*args, timeout=120, check=True, text=True):
    r = subprocess.run(["git", "-C", work, *args], capture_output=True, timeout=timeout, env=ENV)
    if check and r.returncode:
        raise RuntimeError(r.stderr.decode(errors="replace")[-200:])
    return r.stdout.decode(errors="replace") if text else r.stdout


class Bare(ast.NodeTransformer):
    """Leaves out docstrings and annotations."""

    def body(self, node):
        self.generic_visit(node)
        b = getattr(node, "body", None)
        if isinstance(b, list) and b and isinstance(b[0], ast.Expr) and isinstance(b[0].value, ast.Constant) \
                and isinstance(b[0].value.value, str):
            node.body = b[1:]
        return node

    visit_Module = visit_ClassDef = body

    def visit_FunctionDef(self, node):
        node.returns = None
        return self.body(node)

    visit_AsyncFunctionDef = visit_FunctionDef

    def visit_arg(self, node):
        node.annotation = None
        return node

    def visit_AnnAssign(self, node):
        self.generic_visit(node)
        if node.value is None:
            return ast.Pass()
        return ast.Assign(targets=[node.target], value=node.value)


def parsed(text):
    tree = ast.parse(text)
    functions = [n for n in ast.walk(tree) if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef))]
    marks = {
        "async": any(isinstance(n, ast.AsyncFunctionDef) for n in functions),
        "typed": sum(n.returns is not None or any(a.annotation for a in n.args.args) for n in functions) * 2 > len(functions) > 0,
    }
    return ast.dump(Bare().visit(tree)), marks


def look(sha):
    """The numbers of one pull request, or None if it does not count."""
    lines, files = 0, []
    for row in git("diff", "--numstat", "--no-renames", sha + "^", sha, "--", "*.py").splitlines():
        a, d, path = row.split("\t", 2)
        if a != "-" and not SKIP.search(path):
            lines += int(a) + int(d)
            files.append(path)
    if not 8 <= lines <= 900 or len(files) > 60:
        return None
    code, marks = False, {"async": False, "typed": False}
    for path in files:
        sides = []
        for at in (sha + "^", sha):
            text = git("show", f"{at}:{path}", check=False, text=False)
            if len(text) > 2_000_000:
                return None
            sides.append(text)
        try:
            (old, _), (new, m) = parsed(sides[0]), parsed(sides[1])
        except (SyntaxError, ValueError, RecursionError, MemoryError):
            return None
        code |= old != new
        marks = {k: marks[k] or m[k] for k in marks}
    return {"lines": lines, "files": len(files), **marks} if code else None


def main():
    resource.setrlimit(resource.RLIMIT_AS, (4 << 30, 4 << 30))
    sys.setrecursionlimit(3000)
    shutil.rmtree(work, ignore_errors=True)
    os.makedirs(os.path.dirname(work), exist_ok=True)
    try:
        r = subprocess.run(
            ["git", "clone", "-q", "--bare", "--filter=tree:0", "--single-branch", "--no-tags",
             f"https://github.com/{repo}.git", work], capture_output=True, timeout=150, env=ENV)
    except subprocess.TimeoutExpired:
        finish(rejected="clone timeout")
    if r.returncode:
        finish(rejected="clone failed: " + r.stderr.decode(errors="replace")[-150:])
    log = git("log", "--first-parent", f"-n{MAX_LOG}", "--format=%H%x1f%ct%x1f%P%x1f%s%x1f%b%x1e")
    commits = [c.strip("\n").split("\x1f") for c in log.split("\x1e") if c.strip()]
    commits = [c for c in commits if len(c) == 5]
    known = {l.split("\t")[1] for l in open(os.path.join(here, "../pilot-base/commits.tsv"))}
    if any(c[0] in known for c in commits):
        finish(rejected="in the first base under another name")
    root = git("rev-list", "--max-parents=0", "HEAD").split()[:1]
    by_number, prs = {}, []
    for sha, when, parents, subject, body in commits:
        m = PR.search(subject)
        if not m or not parents:
            continue
        number = int(next(g for g in m.groups() if g))
        by_number.setdefault(number, sha)
        title = subject + " " + body.strip().split("\n")[0][:200] if subject.startswith("Merge") else subject
        prs.append({"sha": sha, "year": int(when) // 31556952 + 1970, "pr": number, "title": title[:200]})
    if len(prs) < 2:
        finish(rejected="no pull requests", commits=len(commits), root=root)
    by_sha = {p["sha"]: p for p in prs}
    # Pull requests a later commit names as the cause of something broken.
    blamed = {}
    for sha, when, parents, subject, body in commits:
        text = subject + "\n" + body
        m = PR.search(subject)
        own = int(next(g for g in m.groups() if g)) if m else None
        found = [(s, "revert") for s in REVERT.findall(text)]
        for m in BLAME.finditer(text):
            if m.group(1) and int(m.group(1)) != own:
                found.append((by_number.get(int(m.group(1))), "blamed"))
            elif m.group(2) and not m.group(2).isdigit():
                found.append((next((s for s in by_sha if s.startswith(m.group(2))), None), "blamed"))
        for bad, how in found:
            if bad in by_sha and bad != sha:
                blamed.setdefault(bad, {"by": sha, "how": how, "why": text[:600]})
    years = collections.defaultdict(list)
    rnd = random.Random(repo)
    for p in prs:
        if not NOT_CODE.search(p["title"]) and p["year"] >= 2019:
            years[p["year"]].append(p)
    for ps in years.values():
        rnd.shuffle(ps)
    order = [p for p in prs if p["sha"] in blamed and p["year"] >= 2019][:TRIED // 2]
    while len(order) < TRIED and any(years.values()):
        for y in rnd.sample(sorted(years), len(years)):
            if years[y] and len(order) < TRIED:
                p = years[y].pop()
                if p not in order:
                    order.append(p)
    if not order:
        finish(rejected="no pull requests that change code", commits=len(commits), root=root)
    git("fetch", "-q", "--filter=blob:none", "--depth=2", "origin", *[p["sha"] for p in order], timeout=200)
    kept = []
    for p in order:
        if len(kept) >= KEPT + sum("blamed" in k for k in kept):
            break
        try:
            seen = look(p["sha"])
        except (RuntimeError, subprocess.TimeoutExpired):
            continue
        if seen:
            kept.append({**p, **seen, **({"blamed": blamed[p["sha"]]} if p["sha"] in blamed else {})})
    if not kept:
        finish(rejected="no pull request of the right size", commits=len(commits), root=root)
    at = kept[0]["sha"]
    paths = git("ls-tree", "-r", "--name-only", at).splitlines()
    python = [p for p in paths if p.endswith(".py")]
    wanted = sorted((p for p in paths if DEPENDENCIES.search(p) and p.count("/") <= 3), key=lambda p: (p.count("/"), p))[:40]
    texts = {}
    if wanted:
        empty = "4b825dc642cb6eb9a060e54bf8d69288fbee4904"
        git("diff", "--numstat", empty, at, "--", *wanted, check=False)  # fetches them at once
        for p in wanted:
            texts[p] = git("show", f"{at}:{p}", check=False)[:60000]
    finish(prs=kept, commits=len(commits), root=root, python_files=len(python),
           packages=sum(bool(re.search(r"(^|/)(pyproject\.toml|setup\.py)$", p)) for p in paths),
           src=any(re.match(r"src/[^/]+/__init__\.py$", p) for p in paths),
           marks=sorted({m for p in paths for m, rx in (
               ("custom_components", r"(^|/)custom_components/[^/]+/manifest\.json$"), ("odoo", r"(^|/)__manifest__\.py$"),
               ("kodi", r"(^|/)addon\.xml$"), ("qgis", r"(^|/)metadata\.txt$"), ("ros", r"(^|/)package\.xml$"),
               ("frappe", r"(^|/)hooks\.py$")) if re.search(rx, p)}),
           dependencies=texts)


try:
    main()
except (RuntimeError, subprocess.TimeoutExpired) as e:
    finish(rejected="failed: " + str(e)[-150:])
