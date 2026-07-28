# Architecture Decision Records

`docs/IMPLEMENTATION.md` §5, Working Agreements:

> Every architectural decision that changes an FSD section gets a short ADR in
> `docs/adr/`; the FSD is updated in the same PR.

One file per decision, numbered, named for the decision rather than for the
component. Short — the point is the *argument*, so an ADR that does not say
what was given up is not finished. Written when the decision is made, and left
alone afterwards: a decision that turns out wrong gets a **new** ADR that
supersedes the old one, because the record of what was believed at the time is
the reason to keep any of this.

Sections: context (the forces, not the feature), decision, consequences —
including the costs, named — and the alternatives that were actually weighed.

| # | Decision | Status | FSD |
|---|---|---|---|
| [0001](0001-erosion-as-a-filter-not-a-bake.md) | Erosion is a filter re-applied from the document, not a bake | accepted | FR-TER-3a (new), FR-TER-3 (amended) |
| [0002](0002-controls-are-cut-by-measurement.md) | A control earns its place by measurement, or it becomes a constant | accepted | FR-TER-3a (derived octave count) |

Both were written on 2026-07-28 for decisions made on 2026-07-26, which is why
each carries two dates — the decision's, and the record's. They are the first
in the directory; the FSD changes they cover were made before it existed.
