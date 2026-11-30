# ADR 0003: Stable node IDs and source coordinates

**Status:** ACCEPTED (approved by the maintainer, 2026-11-30)
**Date:** 2026-11-29
**Evidence:** [research/r0/REPORT.md](../../research/r0/REPORT.md), section "PyCG as a library"

## Context

SDD §8.1 requires semantic IDs that are deterministic within a snapshot and do not depend on line numbers, with cross-snapshot alignment kept as a separate relation. Golden tests, before/after alignment, scenario stub identity (SDD §9.2) and scenario import/export all depend on these IDs. ADR 0001 selected PyCG 2.0 for the call graph and Ruff `=0.0.22` as the shared parser.

R0 established:

- PyCG identifies symbols by canonical dotted names (`shop.orders.create_order`). It identifies callsites as `module:line:col#end_line:end_col`, plus a `#n` suffix when several implicit calls share a span.
- Every PyCG callsite maps to exactly one Ruff AST node range: 7,931 resolved and 205 unresolved sites on `pip/_internal`, plus the fixture and probes, with no mismatch. Explicit calls map to `ExprCall`. Implicit calls map to an expression, a statement (`x &= y`) or an f-string interpolation element. Decorators map to the decorator expression.
- PyCG columns are 0-based UTF-8 byte offsets (verified with Cyrillic and emoji before a call on the same line).

## Decision

### 1. ID grammar

```
id       = snapshot ":" kind ":" symbol [ "@" path ] [ "#" ordinal ]
snapshot = "b" | "h"                      ; before / after (head)
kind     = "mod" | "fn" | "cls" | "param" | "call" | "expr" | "cond" | "ret" | "ext" | "eff"
symbol   = canonical dotted name of the enclosing module, class or callable
path     = AST field path from the enclosing callable (or module) to the node
ordinal  = 1-based, only when two nodes would otherwise get the same id
```

Examples for the checkout fixture:

| Node | ID |
|---|---|
| Changed callable | `h:fn:shop.pricing.calculate_discount` |
| Parameter `discount` | `h:param:shop.pricing.calculate_discount@args.discount` |
| Call `calculate_total(price, discount)` | `h:call:shop.orders.create_order@body[0].value` |
| Predicate `total > 75` | `h:cond:shop.orders.create_order@body[1].test` |
| Return in the true path's join | `h:ret:shop.orders.create_order@body[2]` |
| External `get_fee` | `h:ext:shop.external.get_fee` |
| Implicit `__str__` in `f"{req}"` | `h:call:<caller>@body[3].value.values[1]#implicit:str` |

### 2. Rules

1. **Symbols use PyCG's canonical names, with redefinitions split by us.** PyCG merges all definitions of one name in one scope (conditional `def`, redefinition) into a single node that carries the first definition's span. The adapter detects such duplicates in the Ruff AST and creates one node per definition: the first keeps the bare name, later ones get `#2`, `#3` in source order. Calls that PyCG resolves to the merged name become `POSSIBLE` edges to every definition, with a diagnostic. They are never `RESOLVED` to one arbitrary body.
2. **Paths are AST field paths**, using Ruff field names with list indices (`body[1].test`, `value.args[0]`). They are computed by walking the Ruff AST from the enclosing callable. No line or column appears in an ID.
3. **PyCG sites are converted, not reused.** Each PyCG site is mapped to its Ruff node by span (proven exact in R0), then given the path ID. Implicit sites append `#implicit:<role>`, where the role comes from PyCG's construct (`str`, `iter`, `enter`, `add`, …).
4. **IDs are scoped to one snapshot.** `b:` and `h:` IDs are never compared directly. Cross-snapshot alignment is the `matches[]` relation (SDD §8.1), built separately:
   - symbols: by canonical name, then unique structural match for moves and renames;
   - nodes inside a callable: by (kind, normalized source text, occurrence ordinal among equal text in the aligned callable), with AST path as a tie-breaker. Unmatched or ambiguous nodes are reported as `AMBIGUOUS`, never force-matched.
5. **Source coordinates are evidence, not identity.** Each node keeps `{path, start_line, start_column, end_line, end_column}` for its own snapshot. Lines are 1-based. Columns are 1-based UTF-8 byte offsets (PyCG's 0-based column + 1). Ranges are end-exclusive. The UI converts to UTF-16 or code points for display.

## Alternatives considered

| Option | Why not |
|---|---|
| Use PyCG site strings as IDs | They contain line and column numbers, so any edit above a call changes the ID |
| Hash of node source text | Two identical calls in one function collide; ordinals would still be needed and are less readable |
| Line-based IDs with a cross-snapshot line map | Violates SDD §8.1; fragile under reformatting |
| Content-addressed IDs across snapshots | Mixes identity with alignment; a changed node would get a new ID and lose its link to the old one |

## Consequences

- IDs are readable in JSON, golden files and scenario exports.
- Inserting a statement above a node changes its path (`body[1]` → `body[2]`) in that snapshot only. Alignment absorbs this through normalized text and ordinals. Golden tests assert IDs per snapshot.
- Scenario files store `h:`/`b:` IDs together with the commit SHA. On import, IDs are validated against the snapshot (SDD §10, scenario portability).
- Requires a small Ruff AST path builder. R0 showed the span mapping it needs works.

## Resolved questions (probe, 2026-11-29)

- **Repeated definitions:** three `def pick` in one module (two under `if/else`, one at top level) become one PyCG node `q.m.pick` with lines `[4, 5]`; the call resolves to that one name. This is handled by rule 1.
- **Lambdas:** named `<enclosing>.<lambda1>`, `<lambda2>` in source order, deterministic across runs. Used as `symbol` as is. Inserting a lambda renumbers later ones in that snapshot only, and alignment absorbs it like any path change.
- **Comprehensions:** no separate symbol; calls inside them belong to the enclosing callable. Their nodes get ordinary paths (`body[2].value.elts[0].elt`).
- **Determinism:** two runs on the same input produce byte-identical PyCG output.

## Review

- [x] Maintainer approval (2026-11-30)
