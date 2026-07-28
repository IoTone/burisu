# ADR 0001 — Erosion is a filter re-applied from the document, not a bake

- **Status**: accepted
- **Date**: 2026-07-26 (recorded 2026-07-28)
- **Changes**: `FSD.md` FR-TER-3a (new), FR-TER-3 (amended)
- **Implemented by**: M4.5 (`docs/IMPLEMENTATION.md`)

## Context

FR-TER-3 originally described erosion as thermal and hydraulic simulation
"previewable before apply". Apply meant *bake*: the passes ran once, wrote the
heights, and the result was the terrain from then on. That has three
consequences the product cannot live with.

**The amount could only go up.** Applying forty hydraulic passes and then
wanting thirty meant regenerating and starting again, because the thirty are
not a subset of the forty — they are a different, earlier state that no longer
exists. A slider that only moves one way is a button.

**Undo had to carry a heightmap.** Every apply pushed a whole 512² buffer onto
the undo stack, encoded as a PNG inside a `SetKind`. That is megabytes per
click, against a document that is otherwise kilobytes, and it made the erosion
verbs structurally different from every other edit in the product.

**And it fixed the resolution.** A baked map is a map at the size it was baked
at. Changing the resolution afterwards is a resample, not a re-derivation, so
the detail the larger map could have carried is gone before it is asked for.

Separately, the simulated passes give one *kind* of erosion — diffusive slumping
and downhill transport. They do not produce the branching gully networks that
read as "eroded" at a glance, and iterating them until they do is expensive and
still does not get there.

## Decision

**Erosion parameters live in the document and the chain re-runs from the
generator every time anything upstream changes.** Nothing is baked; the heights
buffer is derived, never authoritative.

Two mechanisms, both non-destructive:

1. **A non-simulated erosion filter** (FR-TER-3a) — a single compute pass over
   any heightmap that adds branching gullies and ridges, evaluated per point
   with no neighbourhood iteration. Its parameters are `ObjectKind::Terrain::
   erosion`; undo is the ordinary `SetKind` that carries them.
2. **The simulated passes become amounts** (FR-TER-3, amended) —
   `thermal_passes` and `hydraulic_passes` are counts in the document that the
   renderer re-runs over a fresh base. The Lab shows sliders rather than
   apply-again buttons, and the count can be lowered.

The filter's octave count is **derived from the map resolution** rather than
dialled. Past the Nyquist limit for the map, more octaves change nothing; at
the default gully scale that was five eighths of the slider's travel — a
control that goes dead with no indication that it has.

## Consequences

**Good.** Every erosion control is reversible by moving it back. The document
stays kilobytes. Changing the map size re-derives the gullies at the new
resolution instead of resampling them. The filter is one pass rather than a
loop, so it is affordable on the Pi tier where an iterated simulation is not.

**Costs, accepted.** The chain re-runs on every upstream edit, so a slider drag
pays for the generator, the bedding, the filter and the passes each frame —
which is why the render graph caches by a key over the whole terrain payload
(`TerrainKey`) rather than by a dirty flag. And the filter is an *appearance* of
erosion, not a simulation of it: it does not conserve mass and it does not know
where water goes. That is the trade the technique makes and it is the right one
here, but it means the two mechanisms are not interchangeable and both are
offered.

**Attribution.** The technique is Rune Skovbo Johansen's *Fast and Gorgeous
Erosion Filter* (2026), descended from Clay John's *Eroded Terrain Noise* and
Felix Westin's fork. It is implemented **from the published description, not
from anyone's source**: the structure, naming, shaping functions and constants
are ours, and where the article quotes a value we re-derived or re-tuned it for
our own units. The deviations are listed in the header of
`crates/burysu-core/src/erosion.rs`.
<https://blog.runevision.com/2026/03/fast-and-gorgeous-erosion-filter.html>

## Alternatives considered

**Keep the bake, add an unbake.** Storing the pre-erosion heights alongside the
post-erosion ones makes the operation reversible without making it derived. It
doubles the buffer, it does not compose (two bakes need two backups), and it
still resamples on a resolution change.

**Simulate harder.** A full pipe-model hydraulic simulation does produce
channel networks. It is iterative, it wants many passes to converge, and NFR-5
allows five seconds for 200 iterations at 512² — on the desktop tier. It stays
on the roadmap as a quality option; it cannot be the thing that makes a
landscape look eroded while a slider is moving.
