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
  the object there to the one looked for; paths are at most five keys, then
  "anywhere inside".
- A search first goes back to where the object came from, then forward to
  everywhere it goes. Two calls of a function that makes a new object are
  kept apart, unless the function keeps what it makes.
- Units are read only when a search comes to a name they mention.
- Calls of values (tables of functions, callbacks, methods taken by a
  computed name) are bound when a search needs them, by a nested search for
  their callees. A nested search that does not end does not fail the outer
  one: the call stays unresolved, which the report counts.
- An object given to code outside the analyzed code is followed no further:
  what that code does is a note. An object of unknown origin is a gap.
- A call without a target is a possible call of what the search finds. For
  an argument of a function nothing calls, it is a possible call of the up
  to three classes with a method by the name.
- Limits count states, never time, so a report does not depend on the
  machine: 30,000 states for a question, 500,000 with the searches it
  starts, 2,000,000 for a snapshot.

## Alternatives considered

A whole-program points-to analysis before the report would answer every
question at once but costs time and memory on each run, also when no changed
value is written anywhere. Following writes by the attribute's name alone
joins unrelated classes: it made one graph grow from 2,800 to 38,000 nodes.

## Consequences

Most reports partial for one or two writes become complete. Large
repositories where an object is used everywhere (a configuration, a service
registry) still reach the limits and stay partial.
