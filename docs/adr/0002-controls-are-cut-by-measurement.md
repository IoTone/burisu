# ADR 0002 — A control earns its place by measurement, or it becomes a constant

- **Status**: accepted
- **Date**: 2026-07-26 (recorded 2026-07-28)
- **Changes**: `FSD.md` FR-TER-3a (the derived-octave-count clause)
- **Implemented by**: M4.5 (`docs/IMPLEMENTATION.md`)

## Context

The erosion filter arrived with thirteen exposed parameters, which is roughly
what the technique has internally. Exposing them all is the path of least
resistance and it is what most terrain tools do.

It is also how a Lab becomes unusable. The FSD's own premise (§8, "scope creep
toward full Bryce parity" as a **High**-likelihood risk) and the product's
positioning both say the quality should live in the presets and the controls
should be few and legible. Thirteen sliders over one operator is neither.

The question is which seven to keep, and "which ones feel important" is not an
answer anyone can check.

## Decision

**Sweep each candidate control over its full slider range and score it by mean
per-channel difference in a rendered frame.** Keep the ones that reshape the
terrain; make the rest constants at their best-measured value.

The results, and what each one bought:

- **Octave count** was the clearest cut. Past the Nyquist limit for the map
  size it changed **nothing** — at the default gully scale, five eighths of its
  travel was dead. It is now derived from the map resolution
  (`effective_octaves`), which is why FR-TER-3a says so rather than leaving it
  to the implementation.
- **Lacunarity, gain, flow persistence, flow reach** became constants. Each
  either stopped responding partway along its range or only ever made the
  result worse.
- **Ridge rounding and crease rounding** were the two weakest surviving
  controls, and they do the same kind of thing. They became one `rounding`.

The same measurement decided what is per-band and what is shared when the
filter later grew three altitude bands: sweeping `strength` in one band moved a
frame by 16.4 mean levels and `gully_weight` by 11.3, against under 3.2 for
`detail` and `rounding`. The weak three describe what gullies *look like* and
are shared; the strong ones describe where and how much, and are per band.

## Consequences

**Good.** Seven controls that all do something, and a documented reason for
each absence — which is a better answer to "why can't I set the lacunarity"
than "we didn't think you'd want to". The method generalises: it is now the
test any new control has to pass, and it has already been applied twice.

**Costs, accepted.** The constants are tuned for *our* units and our default
scale; someone using the filter very far from the presets may find a pinned
value that they would have wanted. Re-exposing one is cheap — the fields exist,
they are just not in `ErosionShape` — so the cost is a decision to revisit, not
a rewrite.

**Compatibility.** `ErosionFilter` and `ErosionShape` carry `#[serde(default)]`
at the struct level, so documents written on either side of the cut still load
and unknown fields are ignored rather than fatal.

## Alternatives considered

**Expose everything behind an "advanced" disclosure.** This is the usual
compromise and it does not work here: a dead control is still dead behind a
triangle, and the octave slider's problem was not that it was intimidating but
that most of it did nothing. Hiding it would have hidden the evidence.

**Pick by intuition and iterate on feedback.** Faster to start, and it defers
the cost to whoever is using the tool. The measurement took one afternoon and
produced a number per control that anyone can re-run and disagree with, which
is the property that matters — the decision is auditable rather than
authoritative.
