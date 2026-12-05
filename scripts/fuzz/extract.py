"""Copy one function and its cases from a generated module.

    python3 scripts/fuzz/extract.py MODULE.py NAME > repro.py
"""
import ast
import sys

src = open(sys.argv[1]).read()
name = sys.argv[2]
tree = ast.parse(src)
for node in tree.body:
    if isinstance(node, ast.FunctionDef) and node.name == name:
        print(ast.get_source_segment(src, node))
    if isinstance(node, ast.Assign) and getattr(node.targets[0], "id", "") == "CASES":
        cases = [c for c in ast.literal_eval(node.value) if c[0] == name]
print()
print("CASES = " + repr(cases))
