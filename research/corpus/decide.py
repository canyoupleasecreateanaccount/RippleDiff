"""Which field a repository belongs to, by what its dependency files name.

Every package a field lists speaks for that field; one that several fields
list, or that many repositories of any field use (`numpy`, `click`,
`pillow`), says less. The search that found the repository only decides
between fields that are close, and where the files name nothing.
"""
import re
import sys
from collections import Counter, defaultdict

from fields import FIELDS

NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]*")
# Packages that say little about what a project is for, and by how much
# less than one that belongs to a single field.
WEAK = {
    "numpy": 0.2, "pandas": 0.4, "matplotlib": 0.3, "scipy": 0.4, "pillow": 0.3, "click": 0.3,
    "typer": 0.3, "rich": 0.3, "pytest": 0.0, "black": 0.0, "ruff": 0.0, "mypy": 0.0, "tox": 0.0,
    "flake8": 0.0, "pylint": 0.0, "coverage": 0.0, "nox": 0.0, "sphinx": 0.0, "docutils": 0.1,
    "mkdocs": 0.0, "mkdocs-material": 0.0, "setuptools-scm": 0.0, "hatchling": 0.0, "poetry-core": 0.0,
    "build": 0.0, "virtualenv": 0.1, "hypothesis": 0.0, "packaging": 0.2, "platformdirs": 0.2,
    "invoke": 0.1, "werkzeug": 0.3, "gunicorn": 0.5, "uvicorn": 0.4, "celery": 0.5, "sqlalchemy": 0.5,
    "alembic": 0.3, "psycopg2": 0.4, "psycopg2-binary": 0.4, "redis": 0.4, "aiosqlite": 0.4,
    "aiohttp": 0.4, "websockets": 0.4, "protobuf": 0.3, "urllib3": 0.1, "networkx": 0.3, "numba": 0.4,
    "scikit-learn": 0.5, "boto3": 0.5, "botocore": 0.4, "psutil": 0.3, "docker": 0.5, "gitpython": 0.4,
    "cryptography": 0.4, "pyjwt": 0.2, "passlib": 0.2, "bcrypt": 0.2, "lxml": 0.4, "beautifulsoup4": 0.6,
    "bs4": 0.6, "markdown": 0.3, "babel": 0.2, "notebook": 0.1, "ipywidgets": 0.3, "jupyterlab": 0.1,
    "voluptuous": 0.5, "argcomplete": 0.3, "docopt": 0.4, "tomlkit": 0.4, "graphene": 0.8,
    "pyarrow": 0.5, "dask": 0.6, "h5py": 0.4, "seaborn": 0.3, "plotly": 0.6, "streamlit": 0.6,
    "openpyxl": 0.6, "xlsxwriter": 0.6, "transformers": 0.8, "datasets": 0.6, "wandb": 0.6,
    "tiktoken": 0.6, "openai": 0.8, "pynput": 0.6, "pyautogui": 0.6, "opencv-python": 0.6,
    "opencv-python-headless": 0.6, "imageio": 0.5, "scikit-image": 0.6, "gym": 0.8, "cookiecutter": 0.4,
    "protobuf-compiler": 0.0, "tornado": 0.6, "gevent": 0.4, "anyio": 0.3, "pyopenssl": 0.3,
    "prometheus-client": 0.4, "geopy": 0.8, "feedparser": 0.8, "sympy": 0.6, "uvloop": 0.3, "onnxruntime": 0.7,
}
# Files only projects of one kind have (see `pick.py`).
MARKS = {"custom_components": "iot", "odoo": "web", "kodi": "media", "qgis": "maps", "ros": "iot"}
# Topics that do not say what a package without known dependencies is for.
PLAIN = {"library", "dev-tools", "documents"}
LISTED = {field: set(packages.split()) for field, (_, _, _, packages) in FIELDS.items()}
OWNERS = Counter(p for packages in LISTED.values() for p in packages)


def names(dependencies):
    """The packages the dependency files name; those for tests, docs and
    builds are left out where the file says so."""
    found = set()
    for path, text in dependencies.items():
        base = path.rsplit("/", 1)[-1].lower()
        if re.search(r"dev|test|doc|lint|build|ci", base) and base != "pyproject.toml":
            continue
        if base.startswith("requirements") or "requirements" in path:
            for line in text.splitlines():
                m = NAME.match(line.strip())
                if m and not line.strip().startswith(("-", "#")):
                    found.add(m[0])
        elif base.endswith((".yml", ".yaml")):
            found.update(m for m in re.findall(r"^\s*-\s*(?:[\w-]+::)?([A-Za-z0-9][\w.-]*)", text, re.M))
        elif base in ("pyproject.toml", "pipfile", "setup.cfg", "tox.ini"):
            section = ""
            for line in text.splitlines():
                if m := re.match(r"\s*\[+([^\]]+)\]+\s*$", line):
                    section = m[1].lower()
                    continue
                if re.search(r"dev|test|doc|lint|build-system|tool\.(?!poetry|pdm|hatch|uv)|testenv", section):
                    continue
                found.update(NAME.match(q)[0] for q in re.findall(r"""["']([A-Za-z0-9][^"']*)["']""", line))
                if m := re.match(r"\s*([A-Za-z0-9][\w.-]*)\s*(?:=|[<>~!]=|$)", line):
                    found.add(m[1])
        else:
            found.update(NAME.match(q)[0] for q in re.findall(r"""["']([A-Za-z0-9][^"']*)["']""", text))
    return {n.lower().replace("_", "-").strip(".-") for n in found}


def scores(packages):
    out = defaultdict(float)
    for field, listed in LISTED.items():
        for p in listed & packages:
            out[field] += WEAK.get(p, 1.0) / OWNERS[p]
    return out


def field(dependencies, marks, searched):
    """`searched`: the fields whose topics found it. Returns the field and
    what decided: `files`, `files and topic`, `marks` or `topic`."""
    found = scores(names(dependencies))
    for mark in marks:
        if mark in MARKS:
            found[MARKS[mark]] += 2
    if found:
        # A topic the maintainers chose settles what the files leave open.
        total = {f: s + (0.75 if f in searched else 0) for f, s in found.items()}
        best = max(total, key=lambda f: (total[f], f))
        if found[best] >= 0.5:
            alone = max(found, key=lambda f: (found[f], f)) == best
            return best, "files" if alone else "files and topic"
    if not found and set(searched) <= PLAIN and any(
            p.rsplit("/", 1)[-1] in ("setup.py", "pyproject.toml", "setup.cfg") for p in dependencies):
        return "library", "a package without them"
    if searched:
        return max(searched, key=lambda f: (searched[f], f)), "topic"
    return "library", "nothing"


if __name__ == "__main__":
    sys.exit(__doc__)
