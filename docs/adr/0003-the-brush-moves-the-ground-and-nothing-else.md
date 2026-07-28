# ADR 0003 — The brush moves the ground and nothing else

- **Status**: accepted
- **Date**: 2026-07-28
- **Changes**: `FSD.md` FR-TER-4 (amended), `UX.md` §5.5

## Context

FR-TER-4 originally listed five brush verbs — raise, lower, smooth, flatten,
noise — applied by a compute shader to the heightmap. That list is the standard
one, and each entry is a plausible thing to want.

Two questions have to be answered before any of them can be built, and the
answers narrow the list sharply.

**What does a brush write into?** Writing the heightmap directly makes the
result of a stroke depend on the resolution it was drawn at, makes undo carry a
buffer, and bakes the stroke ahead of every rule that would otherwise run over
it. The alternative is to store the *stroke* — the path and the brush — and
rasterize it into a mask the chain reads. That keeps the document kilobytes,
makes a whole drag one undoable command, keeps the painting
resolution-independent, and lets the painting sit at a chosen point in the
chain rather than at the end of it.

**What is a brush *for*?** A brush is a direct instrument: you push the ground,
the ground moves, and the result is under the cursor while you draw it. The
only thing you need to know to use one is where you want the change. That rules
out a whole category of otherwise-attractive targets — anything that changes
*which rule governs a region* rather than changing the region. Those are
useful, but their result depends on parameters in another panel, so the
feedback loop runs through something you cannot see while drawing. The tell is
in the panel: a direct target needs one word, an indirect one needs a sentence.

## Decision

**Strokes, not pixels.** The document holds the path and the brush.
`burysu-core/src/paint.rs` rasterizes the list into masks at a fixed resolution
independent of the terrain's; a stroke is the brush falloff over the path's own
distance field, so how fast the pointer was sampled cannot change the result.

**Two channels, both signed.**

| Channel | `+` | `−` |
|---|---|---|
| **height** | raise | carve |
| **relief** | soften | sharpen |

These are the two independent things a hand can do to a surface: where it is,
and how crisply it is cut. *Lower* is *raise* with a sign. *Flatten* is not
included — it needs a per-stroke target height, which breaks the property that
lets any number of strokes cost two passes. *Noise* is a rule, and rules belong
to the operator that owns them.

**Relief is one kernel with a sign**, not two filters. Positive walks each
texel toward its local mean, which is a blur; negative walks it away, which is
the same kernel run backwards — an unsharp mask, and the exact inverse rather
than a second operation chosen to look opposite.

**The sign is not a second control.** A brush that could only add needs a
separate eraser, an eraser that behaves differently from the thing it erases,
and twice the panel. One signed number under a ± toggle is four verbs with half
the vocabulary.

**The brush acts early** — immediately after the generator, before bedding and
before the gullies. A painted ridge is therefore bedded, eroded, weathered and
coloured by everything downstream rather than sitting on top of it.

**A preset clears the painting.** A preset is a whole landscape, not a set of
sliders; strokes are placed against the ground that was under them, and that
ground is exactly what a preset replaces. Kept, they land on features that no
longer exist, which reads as the preset being broken rather than as the paint
being stale. It is one undo either way, and clearing is the visible choice.

## Consequences

**Good.** The panel is two chips of one word each with no explanatory sentence.
Nothing else in the renderer reads the masks, so the erosion filter does not
know that paint exists and its parameter block is a plain fixed-size header.
Painting is non-destructive: the generator, the beds, the gullies, the
simulated passes and the plants all stay live underneath, reseeding keeps the
painting, and every stroke is an ordinary undoable command.

**Costs, accepted.** *"No gullies on this plateau"* is not expressible as a
stroke. It is expressible as an erosion band setting, which is where it
belongs, but that is a global statement rather than a local one. Flattening a
region needs several strokes rather than one. Both are real limits and both are
the price of the brush staying one legible instrument.

## Alternatives considered

**Painted masks on the erosion bands** — a target per altitude band, where
painting one says *this band's settings apply here*, overriding the altitude
window. The mechanism works and is elegant: read the positive paint as a
normalized target distribution and interpolate the altitude weights toward it,
and the three weights still sum to exactly one, so no terrace appears along the
edge of a stroke. It was rejected as a **brush** target, not as a capability:
it is the indirect instrument described above, sitting behind the same button
as the direct one and behaving nothing like it. If painted regions are wanted,
they should arrive as a **mask on an operator**, edited where that operator is
edited and named for what it does.

**A separate eraser per brush.** Doubles the target list to say what a sign
already says, and invites an eraser whose falloff differs from the brush's.

**Flatten as a third channel.** Needs a per-stroke target height, so strokes
stop merging into one mask and the cost stops being two passes regardless of
how many strokes there are. Worth revisiting only with that property given up
deliberately.
