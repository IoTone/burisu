# ADR 0004 — The erosion regions are a sediment budget, not a climate

- **Status**: accepted
- **Date**: 2026-07-28
- **Changes**: `FSD.md` FR-TER-3a (region wording), `UX.md` §5.1

## Context

The erosion filter carves in three altitude regions rather than applying one
parameter set from sea level to the summit, because a hillside does not weather
the same way at every height and the eye knows it.

Three regions is the right number. The question this record answers is *what
they are regions of*, because that decides their names, their defaults, and
where their boundaries go — and one plausible answer is wrong in a way that
only shows up on three of the four palettes.

## Decision

**The regions are stages in a sediment budget: source, transport, sink.**

Follow a grain of rock down a hillside and it passes through three places:

| Region | What happens to material |
|---|---|
| **summit** | *Removed.* Bare rock sheds; nothing arrives to replace what leaves. |
| **hillside** | *In transit.* Flow concentrates into channels and incises them. |
| **valley** | *Arrives and stays.* Grade drops, flow spreads, debris settles. |

That is why the three want different settings, why the deposited sediment is a
different tone in each (`material_sediment` — dark organic alluvium in the
bottoms, scree dust on the tops), and why the middle one keeps the filter's own
defaults: transport is the branching-gully case the technique was built for.

**The boundaries are where the material palette changes colour.**
`material_bands(name)` reads the two lines off the palette's own layer
windows — the altitude its ground cover stops at, and the altitude its cap
layer starts at. A preset that chooses a palette chooses those lines with it.

## Consequences

**Good.** The region you are tuning is the region you can *see*, on every
palette rather than on the one the numbers were first fitted to. The naming
survives contact with the content: an arctic palette has no green lowland and a
desert has no snowline, and neither fact changes where debris ends up.

**The bug this fixes is concrete.** The lines defaulted to 0.55 and 0.74 —
verdant's — for every scene. The desert palette's sand stops at 0.52 and its
caprock starts at 0.45, so on a desert preset the middle region straddled two
colours and the top region began a third of the way above where the rock
actually changed. Three of the four palettes were banded against a fourth
palette's geography.

**Costs, accepted.** The two lines remain independently settable, so a user can
still pull them off the palette — the alignment is a default, not a constraint,
and re-picking a palette moves them back. The stored field names stay
`treeline` and `snowline`: they name the same two numbers, every saved document
carries them, and renaming a document field to improve a label is a bad trade.
The language spells them `lower` and `upper`, with the old words still
accepted.

## Alternatives considered

**Name them for the process — source, transport, sink.** Exactly what they
are, and nobody can picture them. The names have to survive being read as tab
labels by someone who has not read this document.

**Call the middle one `slope`.** The shortest word for the place, and already
taken: the filter uses *slope* for steepness in `slope_onset` and
`protect_flats`, and the material uses it for its own windows. One word meaning
two things one panel apart is worse than a longer one that means one thing.

**Name them for climate — treeline and snowline, lowland/montane/alpine.**
This is the intuitive framing and it is what the words in the code said. It
fails on content: trees and snow are climate, the palettes are not all
temperate, and a name that is wrong for three of four presets is worse than a
duller one that is right for all of them. It also invites the boundaries to be
*fixed*, since a treeline sounds like a fact about the world rather than a
property of the current palette.

**Derive the regions from slope or curvature instead of altitude.** Closer to
the underlying physics — sediment goes where the grade lets it. But it decouples
the regions from the palette, which is keyed to altitude, and the whole value of
having regions is that you can see which one you are editing. Worth revisiting
only alongside a material system keyed to the same quantity.

**Let each palette carry its own three region *settings*, not just the lines.**
Tempting, and it would make a preset one object instead of two. It also makes
the erosion filter unusable without a palette and turns every palette into a
place erosion has to be tuned. The lines are the coupling worth having; the
settings are not.
