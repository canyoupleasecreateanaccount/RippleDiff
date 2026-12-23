#!/usr/bin/env python3
"""Fills in what CPython gives for the calls listed in tests/values/*.txt.

    python3 -I scripts/values-expect.py tests/values/*.txt

A file holds the modules of a small project (`=== file PATH`) and calls
(`=== values`, one `module.function(1)` a line). NNN in the modules is 1 in
the old version and 2 in the new one. The script runs each call in both and
writes the two results below it; the test
`values_are_those_of_cpython` checks that Explore shows the same ones.
"""

import os
import re
import subprocess
import sys
import tempfile

RUN = """
import importlib, sys
root, module, function, args = sys.argv[1:]
sys.path.insert(0, root)
try:
    print(repr(getattr(importlib.import_module(module), function)(*eval(args))))
except Exception as e:
    print("raises " + type(e).__name__ + ": " + str(e))
"""


def files_of(lines):
    files, calls, current = {}, [], None
    for line in lines:
        if line.startswith("=== file "):
            current = files.setdefault(line[9:].strip(), [])
        elif line.startswith("=== values"):
            current = calls
        elif current is not None:
            current.append(line)
    return files, [c for c in calls if c.strip() and not c.startswith("  ")]


def result(files, version, call):
    module, function, args = re.fullmatch(r"([\w.]+)\.(\w+)\((.*)\)", call).groups()
    with tempfile.TemporaryDirectory() as root:
        for path, lines in files.items():
            path = os.path.join(root, path)
            os.makedirs(os.path.dirname(path), exist_ok=True)
            with open(path, "w") as f:
                f.write("\n".join(lines).replace("NNN", version) + "\n")
        args = f"({args},)" if args else "()"
        done = subprocess.run(
            [sys.executable, "-I", "-c", RUN, root, module, function, args],
            capture_output=True,
            text=True,
            check=True,
        )
    return done.stdout.rstrip("\n")


for name in sys.argv[1:]:
    with open(name) as f:
        text = f.read()
    files, calls = files_of(text.split("\n"))
    out = text[: text.index("=== values")] + "=== values\n"
    for call in calls:
        out += f"{call}\n  before: {result(files, '1', call)}\n  after: {result(files, '2', call)}\n"
    with open(name, "w") as f:
        f.write(out)
