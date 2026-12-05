# ADR 0004 — Explore inputs for related calls

**Status:** PROPOSED
**Date:** 2026-12-02

## Context

A bounded search can find a changed return in a callee and miss it upstream. In
a two-hop regression fixture, the old sampler tried 101 at the changed leaf
and never tried 106 at the outer caller, which subtracts 5 before calling
the intermediate function. Large argument grids also leave combinations
uncovered and constructor dependencies can prevent instance methods from
running. The evaluator continues to use the bounded AST interpreter in
[ADR 0002](0002-simulation-runtime.md).

## Decision

- The CLI schedules selected callees before callers where possible. A case
  with two concrete, different returns can propose partial inputs for a
  caller. Proposals require a unique resolved call, an argument-to-parameter
  edge, and an argument that is a caller parameter or that parameter plus
  or minus an integer literal. The caller independently evaluates both
  snapshots. At most eight proposed inputs and a quarter of the existing
  per-entry case budget go to replay. Cycles receive a bounded single pass.
- Keep exhaustive enumeration for small grids. Large grids use bounded
  deterministic pairwise coverage before spending any remaining budget on
  the existing fallback sampling.
- Plain receivers with supported, unchanged field initializers can explore
  modeled object inputs under explicit field assumptions. Opaque receivers
  and unsupported paths remain visible as skipped or unknown outcomes.
- Explicit shared stubs can supply or override external calls reached by an
  entry. Explore reports distinguish two equal exceptions from successful
  equal comparisons. The analysis schema is versioned for that contract.

## Alternatives considered

Increasing the case cap spends more evaluation time and leaves related caller
inputs independent. A general constraint solver could handle richer argument
expressions and path predicates but adds dependencies and needs a substantially
larger Python semantics model. These changes reuse the existing graph, parser,
scenario format, and evaluator.

## Evidence and limits

Run `cargo test --locked --test cli explore_replays_changed_inputs_through_two_callers`
and `cargo test --locked --lib combinations_` for witness propagation and
bounded pair coverage. The browser continues to generate scenarios per entry.
Proposed inputs can miss the expected path if another argument or branch
blocks it. A replay candidate becomes evidence only when both simulations
produce comparable results. Independent sampling remains available for every
scheduled entry.

**Review:** Pending maintainer review in the pull request.
