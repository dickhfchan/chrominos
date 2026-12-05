# ADR-0003: Typed CSS values at parse time; immutable stage outputs

* Status: accepted
* Date: 2026-12-04

## Context
A simple engine keeps declarations as token lists and interprets them during
cascade or layout. That spreads parsing across stages, accepts invalid
values late (CSS requires dropping them at parse time) and makes shorthands
awkward. Separately, stages that mutate shared trees make incremental bugs
hard to localise.

## Decision
* `chrominos-css` parses each declaration into a typed `PropertyValue` keyed by `PropertyId`. Shorthands expand into longhands at parse time, and invalid declarations are dropped there, per spec. CSS-wide keywords are a separate `DeclaredValue` variant.
* Each pipeline stage returns a new immutable product (`Document` → `StyleMap` → box tree → `LayoutResult` → `DisplayList`) and does not modify its inputs.

## Consequences
* \+ Later stages pattern-match on enums; an invalid state is unrepresentable.
* \+ Each stage can be tested in isolation, and comparisons localise errors to one stage (`chrominos dump`).
* − Adding a property means touching the `PropertyId`, parser, `ComputedStyle` and cascade. This is deliberate: each step is checked by the compiler.
* − Full recomputation on change. Incremental invalidation will be added behind the same interfaces when scripting needs it.
