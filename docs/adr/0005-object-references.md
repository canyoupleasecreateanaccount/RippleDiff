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
- A function no analyzed code calls gives what it returns to other code, so
  a changed value inside a list, a dict or a tuple it returns reaches its
  `return`, also through a call of outside code (`return copy(rows)`). An
  object of an analyzed class does not: other code would have to read the
  changed attribute by its name, and the report names those that do.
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
  uses there are a gap. What a changed function gives to that code while a
  module is imported (`RATE = load_rate()`, also in the body of a class) is
  a value written to the name.
- A function set on a class by anything but a `def` in it (`area = compute`,
  `Shape.area = compute`, `setattr(cls, "area", compute)`, what a decorator
  of the analyzed code gives) gets the object as its first argument when it
  is called through one, also when it is taken from the object first
  (`f = shape.area`). An assignment to a property is a call of its setter.
- Methods are called without their names by operators, subscripts,
  properties, loops, `with` and builtins (`len(x)`, `str(x)`). The call graph
  has these calls with the source of the whole expression; which part of it
  is which parameter, and what the method gives, is a table (`implicit.rs`)
  that the flow of values and this search share.
- The names a module gives through its own `__getattr__(name)` are bound in
  the copy of the module that is analyzed (`lazy.rs`): a small interpreter
  works out what the function gives for each name of its tables, and a
  function it cannot work out is left as it is. The module is never run.
- An attribute with a computed name (`getattr(x, name)`, `vars(x)[key]`) is
  one of the attributes the classes of `x` have, with the known start or end
  of the name when there is one; a write through one (`setattr(x, name, v)`)
  changes the object as a whole. Going back from such a place needs a sure
  object: when nothing says what `x` is, the place is a gap and not a link
  to every attribute of the code.
- A method, a function or an object given to code outside the analyzed code
  in a place that calls it (`submit`, `map`, `target=`) is called there with
  the other arguments. `__call__` counts only for an object found exactly,
  not for all that a deep search passes.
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
