# ADR 0005 — Where the reads of a written object are

**Status:** PROPOSED
**Date:** 2026-12-21

## Context

A changed value written to an attribute, an item or a global name goes on to
the reads of the written object. The rules of 0.8.0 followed such a write
only when the object was the function's own, when the class of `self` was
closed, or by the name of the attribute with at most 20 readers. Everything
else made the report partial: 2,048 of the 2,305 partial runs of the pilot.
Calls PyCG gives no target (825 runs) are the same question asked of a
function or a class: which one gets to the place it is called at.

## Decision

- One search answers both, on demand, over places (names, attributes by
  class family, results, instances of a family, results of a call through a
  value) and moves between them (assignments, arguments, stores into
  containers and out of them). A state is a place and the path of keys from
  the object there to the one looked for; paths are at most eight keys, then
  "anywhere inside". A state another one of the search stands for (the same
  place, a path that covers it) is not visited.
- A search first goes back to where the object came from, then forward to
  everywhere it goes. Two calls of a function that makes a new object are
  kept apart, unless the function keeps what it makes. A value a function
  only passes from its argument to its result goes back to the caller that
  gave it, not to every caller.
- Units are read only when a search comes to a name they mention.
- Calls of values (tables of functions, callbacks, methods taken by a
  computed name) are bound when a search needs them, by a nested search for
  their callees. A nested search that does not end does not fail the outer
  one: the call stays unresolved, which the report counts.
- An object given to code outside the analyzed code is followed no further:
  what that code does is a note. An object of unknown origin is a gap.
- A method that puts a value into an object (`rows.append(v)`,
  `d.update(k=v)`) or takes one out by a changed value (`rows.pop(i)`,
  `del rows[i]`) is a write too, also when the method is taken from the
  object first (`add = rows.append`, `map(rows.append, items)`). When the
  object came from other code only, it is a call of that code, not a gap.
- An attribute can be set without being named as one: `setattr(x, name, v)`,
  `vars(x)["rate"] = v`, `x.__dict__.update(rate=v)`. Names written as text
  are followed as that attribute; a computed one, and the dict of an object
  handed to other code, may be any attribute of the object.
- Code of modules outside functions is followed through assignments, calls
  of analyzed functions, defaults of parameters and the same methods; other
  uses there are a gap.
- An annotation says what a name cannot hold: a write into a dict is not
  looked for in a parameter annotated `str`, and a call is no call of a
  function its arguments do not fit.
- A call without a target is a possible call of what the search finds. For
  an argument of a function nothing calls, it is a possible call of the up
  to three classes with a method by the name.
- Limits count states, never time, so a report does not depend on the
  machine: 75,000 states for a question, 1,000,000 with the searches it
  starts, 8,000,000 for a snapshot, where 32 moves looked at from one state
  count as one more; one write is linked to at most 8,000 reads. Each
  question is asked with 3,000 states first, and those that need more once
  the others are answered, so a hard one does not use up what easy ones
  need. The ends of large searches are kept and used by later ones.
- A call of a value whose callee is not found while writes are followed may
  read the object: the report names the functions handed around so.

## Alternatives considered

A whole-program points-to analysis before the report would answer every
question at once but costs time and memory on each run, also when no changed
value is written anywhere. Following writes by the attribute's name alone
joins unrelated classes: it made one graph grow from 2,800 to 38,000 nodes.

## Consequences

"Complete" has to be true. `scripts/fuzz/flows.py` writes random programs
that hand objects around, runs them in CPython with two versions of a
function, and compares the functions whose result differs with the report.
It found that release 0.8.0 and the first version of this search called
reports complete that missed such a function; what it found is in
`tests/flows/`.

Most reports partial for one or two writes become complete. Large
repositories where an object is used everywhere (a configuration, a service
registry) still reach the limits and stay partial.
