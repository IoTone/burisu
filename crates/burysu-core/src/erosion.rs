//! The erosion *filter* — gullies and ridges laid on top of any height
//! function, evaluated independently per point: no simulation, no droplets, no
//! neighbourhood iteration (FR-TER-3).
//!
//! **Attribution.** The *technique* is Rune Skovbo Johansen's erosion filter
//! (2026), descended from Clay John's *Eroded Terrain Noise* and Felix
//! Westin's fork, and it uses a directional stripe noise he named *Phacelle
//! noise*. This file is written from the published description of how the
//! technique works, not from anyone's source: the structure, naming, shaping
//! functions and constants below are ours, and where the article quotes a
//! value we re-derived or re-tuned it for our own units.
//!   <https://blog.runevision.com/2026/03/fast-and-gorgeous-erosion-filter.html>
//!
//! **How it works, in one paragraph.** Water carves gullies straight down a
//! slope, so we add stripes that run along the terrain's gradient. Rotating a
//! stripe pattern needs a pivot, and a single pivot smears badly far away from
//! itself — so the plane is diced into cells with one jittered pivot each, and
//! neighbouring cells' stripes are blended. Blending a cosine and a sine in
//! parallel lets us read the pair as a point on a circle and renormalize it, so
//! gullies keep an even depth even where cells disagree. Each octave's stripes
//! tilt the local slope, so the next (smaller) octave runs at an angle to it —
//! that's what produces branching. Finally a *mask* closes wherever the ground
//! is too flat to carry a gully (mountain peaks, valley floors, and the crests
//! and floors of every gully already carved), and where it is closed the
//! octave fades to a *fade target* instead. That is what keeps peaks pointed,
//! valleys V-shaped, and ridge lines unbroken by finer detail.
//!
//! This file is the CPU reference; `burysu-gpu/src/erosion.wgsl` mirrors it
//! op-for-op and the two are compared in `burysu-gpu/tests/erosion.rs` — same
//! contract as the noise stack (FSD §7).
//!
//! Two things we do differently from the article, both deliberate:
//!   * We run as a **grid filter** over an existing heightmap rather than
//!     inside an analytic height function, so the input gradient comes from
//!     finite differences over a stencil sized to the gully wavelength. That
//!     makes the filter work on *any* source — procedural, sculpted, or an
//!     imported PNG — at the cost of needing the whole map present.
//!   * We drop the analytic output derivatives. The article reports them as
//!     inaccurate and unused, and our renderer takes normals from the
//!     heightmap grid, so carrying them would be dead weight. The *internal*
//!     slope that steers each octave is kept — that one is load-bearing.

use serde::{Deserialize, Serialize};

use crate::paint::Masks;
use crate::strata::Strata;
use crate::terrain::lattice;

/// How one altitude band is carved — and *only* that. Every field here is
/// blended per texel across the band boundaries (see [`ErosionFilter`]), so
/// each one has to be a quantity it is meaningful to be *halfway between*.
/// That is the entry rule for this struct, and it is why the gully scale is
/// not in it: two integers are derived from the scale, and interpolating it
/// steps them.
///
/// The filter has a dozen more numbers in it. They live below as constants,
/// because measuring each one over its whole slider range (mean per-channel
/// difference in a rendered frame) put them in one of two groups: the ones
/// that reshape the terrain, and the ones that either stop responding partway
/// along the slider or only ever make the result worse. Octave count was the
/// clearest case — above the Nyquist limit for the map size it changed
/// *nothing*, which for the default gully scale was five eighths of its
/// travel. That is worse than no control at all, so the count is now derived
/// (see [`effective_octaves`]) and the rest are pinned at the value that won.
///
/// Every field is safe to animate per-frame; the kernel re-reads them each
/// dispatch.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ErosionShape {
    /// Depth of the carving, in gully-wavelength units — the height offset is
    /// `strength * scale`, so gully *steepness* holds still when `scale` moves.
    pub strength: f32,
    /// Share of each octave that is gully rather than inherited ridge shape.
    /// Below 1 the peaks stay pointed — the article's "gully weight" trade.
    pub gully_weight: f32,
    /// Input steepness at which erosion reaches full strength — how much of
    /// the terrain gets gullies at all. Higher reaches onto flatter ground.
    pub slope_onset: f32,
    /// Slope below which nothing is carved at all, in the filter's own
    /// gradient units.
    ///
    /// `slope_onset` sets the ramp's *knee* — the steepness at which erosion
    /// reaches full strength — and the ramp is anchored at the origin, so it
    /// only reaches zero *at* zero. There is no dead zone, and ground at three
    /// degrees still carries about a tenth of the gully amplitude and twice
    /// that of the sediment. On a plain, a seabed, or the apron below a range,
    /// that reads as erosion where no water ever ran.
    ///
    /// This shifts the foot of the same ramp instead of scaling it, which
    /// matters: a multiply would compress the filter's whole amplitude swing
    /// into whatever band it was applied over and leave a bench following a
    /// slope contour — the terrace the control exists to avoid. A shift moves
    /// the ramp and keeps its width, so the transition is exactly as gentle as
    /// it was, and protected ground reaches *exactly* zero rather than nearly.
    /// The knee moves with the foot, which is the honest two-parameter ramp.
    pub flat_guard: f32,
    /// Opacity of the sediment the material deposits along this band's gully
    /// floors — the alluvium that makes a hillside read as eroded even where
    /// the geometry is subtle.
    ///
    /// Per band rather than global because deposition is the half of erosion
    /// that does not follow the carving: the debris leaves the summits and
    /// arrives in the valleys, so a mountain with heavy alluvium on its peaks
    /// and none in its bottoms is the picture drawn backwards. The *tone* of
    /// the deposit is also regional, and comes from the palette rather than
    /// from here — see `material::material_sediment`.
    pub sediment: f32,
}

impl Default for ErosionShape {
    fn default() -> Self {
        Self {
            strength: 0.7,
            gully_weight: 0.6,
            slope_onset: 0.25,
            sediment: 0.55,
            // Zero is exactly the identity — `max(slope - 0, 0) == slope` — so
            // every document and every parity case written before this field
            // existed is bit-identical.
            flat_guard: 0.0,
        }
    }
}

impl ErosionShape {
    /// Clamp to the ranges the kernel is defined on. Applied before every
    /// dispatch, so a hand-edited document (or a stray REPL line) can't hand
    /// the GPU a divergent loop or a zero divisor.
    pub fn sanitized(&self) -> Self {
        let f = |v: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { lo };
        Self {
            strength: f(self.strength, 0.0, 2.0),
            gully_weight: f(self.gully_weight, 0.0, 1.0),
            slope_onset: f(self.slope_onset, 0.05, 8.0),
            flat_guard: f(self.flat_guard, 0.0, 4.0),
            sediment: f(self.sediment, 0.0, 1.0),
        }
    }
}

impl ErosionShape {
    /// Weighted accumulation, for the per-texel blend. Not `Add`/`Mul` impls:
    /// a partly-summed shape is not a valid shape, and giving it arithmetic
    /// operators invites it to escape this file.
    fn accumulate(&mut self, other: &Self, w: f32) {
        self.strength += other.strength * w;
        self.gully_weight += other.gully_weight * w;
        self.slope_onset += other.slope_onset * w;
        self.flat_guard += other.flat_guard * w;
        self.sediment += other.sediment * w;
    }

    fn scaled(&self, k: f32) -> Self {
        Self {
            strength: self.strength * k,
            gully_weight: self.gully_weight * k,
            slope_onset: self.slope_onset * k,
            flat_guard: self.flat_guard * k,
            sediment: self.sediment * k,
        }
    }

    const ZERO: Self = Self {
        strength: 0.0,
        gully_weight: 0.0,
        slope_onset: 0.0,
        flat_guard: 0.0,
        sediment: 0.0,
    };
}

/// One altitude band: a shape, and whether that band erodes at all.
///
/// Off is not "carve nothing here" written as zero strength — it is a real
/// switch, and it fades with the band's own weight, so turning the alpine band
/// off leaves the erosion dying away toward the peaks rather than ending on a
/// contour line.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ErosionZone {
    pub on: bool,
    pub shape: ErosionShape,
}

impl Default for ErosionZone {
    fn default() -> Self {
        Self {
            on: true,
            shape: ErosionShape::default(),
        }
    }
}

/// The bands, in the order they stack up a hillside. Indices into
/// [`ErosionFilter::zones`].
pub const LOWLAND: usize = 0;
pub const MONTANE: usize = 1;
pub const ALPINE: usize = 2;
/// Band names as the console and the assistant spell them.
pub const ZONE_NAMES: [&str; 3] = ["lowland", "montane", "alpine"];

/// The erosion filter: three altitude bands and the controls they share.
///
/// **Why bands.** A mountain does not weather the same way from the bottom to
/// the top, and the eye knows it. Geomorphology names the three regimes:
///
/// * Below the treeline, transport is **diffusive** — soil creep, with roots
///   and regolith binding the surface. Rate goes with the local gradient
///   rather than with concentrated flow, which rounds hillslopes off convex
///   and leaves broad hollows instead of gullies.
/// * Between the lines, it is **advective**: water on bare rock, drag on
///   particles, flow concentrating into channels that incise. Valley bottoms
///   come out concave. This is the branching gully country the filter was
///   built for, and it is why the montane band is the one that keeps the
///   filter's own defaults.
/// * Above the snowline there is little running water. Frost shattering
///   splits rock along cracks and drops angular debris into talus at the foot
///   of the faces, and ice abrades and plucks — sharp arêtes and horns rather
///   than rounded crests, and only where the ground is steep enough to shed.
///
/// One parameter set applied from sea level to the summit gets at most one of
/// those three right. Written from the published descriptions of the processes
/// — see `earthsurface.readthedocs.io/en/latest/hillslope.html` on diffusive
/// versus advective transport, and Britannica's *Periglacial landforms* and
/// Wikipedia's *Glacial landform* on frost shattering, talus, cirques and
/// arêtes — and then tuned by eye in our own units, as with the filter itself.
///
/// So the same seven controls exist three times, keyed to the same thing the
/// material's palette is keyed to — normalized altitude — with the two lines
/// between them exposed as [`treeline`](Self::treeline) and
/// [`snowline`](Self::snowline). The three weights are an exact partition of
/// unity (see [`zone_weights`]), so the filter's total strength is whatever
/// the bands say and nothing leaks in the transitions.
///
/// **What the bands do not each get.** `altitude_bias` and `sediment` are
/// shared. The bias is a smooth global tilt across the whole relief and
/// per-band it would collapse into a second strength slider; the sediment is
/// an opacity on the material, and per-band control of it comes free anyway,
/// because a band that is off deposits no ridge for the material to paint.
///
/// **Where the lines are measured.** On the filter's *input* surface — the
/// generator output, normalized and bedded — not on its own result. The
/// alternative is a filter whose mask depends on its own output, which is
/// either an iteration or a lie. The offset is small next to the full relief,
/// so the bands land within a percent or two of where the material draws the
/// same lines.
///
/// `#[serde(default)]` is on the struct, not the fields, so a document written
/// against an older or newer field set still loads — and a document written
/// before the bands existed loads its flat parameter set into all three (see
/// the `Wire` shim below).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, from = "Wire")]
pub struct ErosionFilter {
    /// Wavelength of the coarsest gullies, as a fraction of the map width —
    /// the size *and* count control, since it also sets how many octaves
    /// resolve.
    ///
    /// **Global on purpose, and it is the one setting that could not be per
    /// band.** Two integers are derived from it: the octave count
    /// ([`effective_octaves`]) and the gradient stencil radius in texels
    /// ([`stencil_radius`]). Interpolating the scale across a band boundary
    /// steps both. Measured over the range the alpine preset's own bands
    /// spanned (0.075 to 0.20 at 256²) that is one octave-count step worth up
    /// to 0.026 of the height range — nearly seven texels of relief — plus
    /// forty-eight stencil steps worth up to 0.013 each, every one of them
    /// falling on an altitude isoline. A contour-following terrace is the one
    /// artefact the whole band design exists to avoid, so the scale stays
    /// shared and everything else blends.
    pub scale: f32,
    /// How far fine gullies spread off the steep faces. Lower keeps fine
    /// detail on steep ground only; higher lets it creep everywhere.
    pub detail: f32,
    /// Softens crests and gully floors alike (0 = razor sharp). The technique
    /// allows separate values for the two; measured over their ranges they
    /// were the two weakest controls in the filter, so they share one slider.
    ///
    /// Shared with `detail` and `scale` rather than per band, and measured
    /// into that group: sweeping either one in a single band moved a rendered
    /// frame by under 3.2 mean levels end to end, against 16.4 for strength
    /// and 11.3 for gully weight. All three describe what the gullies *look
    /// like*; the band settings describe where and how much.
    pub rounding: f32,
    /// Lowland, montane, alpine — see [`LOWLAND`], [`MONTANE`], [`ALPINE`].
    pub zones: [ErosionZone; 3],
    /// Normalized altitude where the lowland band gives way to the montane —
    /// the height the green stops at.
    pub treeline: f32,
    /// Normalized altitude where the montane band gives way to the alpine.
    /// Sanitized to never fall below the treeline; equal to it means no
    /// montane band at all, which is the honest reading of "no middle".
    pub snowline: f32,
    /// Half-width of the crossfade at both lines, in normalized altitude.
    /// Defaults to the same 0.08 the material uses for its own windows, so
    /// the erosion changes over exactly the height the colour does.
    pub blend: f32,
    /// Where on the hillside the carving concentrates, −1..1.
    ///
    /// A real landscape does not erode uniformly. Which end takes it hardest
    /// is what tells two landforms apart: alpine relief is cut from the top,
    /// where the ice and the runoff are and the rock is bare, and its valleys
    /// are floored with the debris. Badlands and canyon country are cut from
    /// the bottom, where the base level is falling and the cliffs are retreating
    /// upward into ground that stays flat until it goes. So `+1` puts the
    /// gullies on the peaks and `−1` puts them in the lowlands, and either way
    /// mid-altitude keeps exactly the strength the slider says — the bias
    /// redistributes the carving rather than adding or removing it.
    pub altitude_bias: f32,
}

impl Default for ErosionFilter {
    fn default() -> Self {
        Self {
            zones: [ErosionZone::default(); 3],
            // The verdant palette's own lines: grass tops out at 0.55 and snow
            // starts at 0.74. Matching them is the whole point — the band you
            // are editing should be the band you can see.
            treeline: 0.55,
            snowline: 0.74,
            blend: 0.08,
            altitude_bias: 0.0,
            scale: 0.11,
            detail: 1.5,
            rounding: 0.2,
        }
    }
}

impl ErosionFilter {
    /// One shape in every band, all three on — the filter as it behaved before
    /// it had bands, and what a pre-band document deserializes to.
    pub fn uniform(shape: ErosionShape) -> Self {
        Self {
            zones: [ErosionZone { on: true, shape }; 3],
            ..Self::default()
        }
    }

    /// Every band carving nothing. Not the same as no filter: the pass also
    /// carries the bedding operator, and callers use this to run it alone.
    pub fn off() -> Self {
        Self::uniform(ErosionShape {
            strength: 0.0,
            ..ErosionShape::default()
        })
    }

    /// Edit all three bands together — what an unqualified "make the gullies
    /// deeper" means, from the console or the assistant.
    pub fn set_all(&mut self, mut f: impl FnMut(&mut ErosionShape)) {
        for z in &mut self.zones {
            f(&mut z.shape);
        }
    }

    /// True when no band would carve anything, so the height path has nothing
    /// to do. The bedding operator shares the pass and is checked separately.
    pub fn is_off(&self) -> bool {
        self.zones.iter().all(|z| !z.on || z.shape.strength <= 0.0)
    }

    /// Clamp to the ranges the kernel is defined on.
    pub fn sanitized(&self) -> Self {
        let f = |v: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { lo };
        let treeline = f(self.treeline, 0.0, 1.0);
        Self {
            zones: self.zones.map(|z| ErosionZone {
                on: z.on,
                shape: z.shape.sanitized(),
            }),
            treeline,
            // Ordering is load-bearing, not cosmetic: `zone_weights` is a
            // partition of unity only while the lines are in order, and a
            // snowline below the treeline would hand the montane band a
            // negative weight and carve the middle of the hill upward.
            snowline: f(self.snowline, 0.0, 1.0).max(treeline),
            blend: f(self.blend, 0.005, 0.4),
            altitude_bias: f(self.altitude_bias, -1.0, 1.0),
            scale: f(self.scale, 0.01, 1.0),
            detail: f(self.detail, 0.2, 6.0),
            rounding: f(self.rounding, 0.0, 1.0),
        }
    }
}

/// The pre-band wire shape, accepted on the way in and never written out.
///
/// A document saved before the filter had bands carries the seven shape fields
/// flat on the filter itself. Dropping them on the floor would quietly reset
/// every saved scene's erosion to the default, so they are read here and
/// loaded into all three bands — which is exactly the behaviour they had.
/// Fields neither shape knows (the `octaves`/`gain`/`lacunarity` set that was
/// pruned earlier) are ignored, as they already were.
/// Derived, and every field an `Option`: "absent" and "present and equal to
/// the default" have to stay distinguishable, or the flat-field path below
/// could not tell a pre-band document from a current one.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Wire {
    zones: Option<[ErosionZone; 3]>,
    treeline: Option<f32>,
    snowline: Option<f32>,
    blend: Option<f32>,
    altitude_bias: Option<f32>,
    sediment: Option<f32>,
    strength: Option<f32>,
    scale: Option<f32>,
    detail: Option<f32>,
    gully_weight: Option<f32>,
    rounding: Option<f32>,
    slope_onset: Option<f32>,
    flat_guard: Option<f32>,
}

impl From<Wire> for ErosionFilter {
    fn from(w: Wire) -> Self {
        let d = ErosionFilter::default();
        let s = ErosionShape::default();
        let flat = ErosionShape {
            strength: w.strength.unwrap_or(s.strength),
            gully_weight: w.gully_weight.unwrap_or(s.gully_weight),
            slope_onset: w.slope_onset.unwrap_or(s.slope_onset),
            flat_guard: w.flat_guard.unwrap_or(s.flat_guard),
            sediment: w.sediment.unwrap_or(s.sediment),
        };
        Self {
            // With no flat fields present this is `[default; 3]` — the same
            // thing the plain default would have given — so the two paths do
            // not have to be told apart.
            zones: w.zones.unwrap_or(
                [ErosionZone {
                    on: true,
                    shape: flat,
                }; 3],
            ),
            treeline: w.treeline.unwrap_or(d.treeline),
            snowline: w.snowline.unwrap_or(d.snowline),
            blend: w.blend.unwrap_or(d.blend),
            altitude_bias: w.altitude_bias.unwrap_or(d.altitude_bias),
            scale: w.scale.unwrap_or(d.scale),
            detail: w.detail.unwrap_or(d.detail),
            rounding: w.rounding.unwrap_or(d.rounding),
        }
    }
}

/// The three band weights at a normalized altitude, in [`LOWLAND`],
/// [`MONTANE`], [`ALPINE`] order.
///
/// Written as differences of one monotone ramp rather than as three separate
/// windows, which makes the partition exact by construction: the three sum to
/// one everywhere, for any lines and any blend width, with no clamp and no
/// divide. That matters because the sum *is* the filter's strength — a
/// partition that dipped to 0.9 in the crossfade would leave a terrace
/// following the treeline, which is the one artefact this whole feature must
/// not introduce.
///
/// Requires sanitized lines (`snowline >= treeline`); out of order, the
/// montane weight goes negative.
pub fn zone_weights(height: f32, p: &ErosionFilter) -> [f32; 3] {
    let ramp = |line: f32| smoothstep(line - p.blend, line + p.blend, height);
    let tree = ramp(p.treeline);
    let snow = ramp(p.snowline);
    [1.0 - tree, tree - snow, snow]
}

/// The band weights with a painted override folded in, and how much of this
/// texel is claimed at all.
///
/// A band's mask has two halves that a user has no reason to think of as
/// separate — where the altitude puts it, and where they painted it — so this
/// resolves them into the single number the band actually reads. The altitude
/// window is the default; paint is the correction.
///
/// **Positive paint is an override, not an addition.** Adding a painted weight
/// to the altitude weights would say "alpine *as well as* lowland here", and
/// the result is the average of two bands, which is not what anyone means when
/// they paint one of them. Instead the positive paint is read as a *target
/// distribution* — normalized, so painting one band asks for that band and
/// painting two asks for the mixture — and the altitude weights are
/// interpolated toward it. Mixing two distributions gives a distribution, so
/// the sum is still exactly one and the partition survives, which the crossfade
/// depends on: a sum that dipped to 0.9 would leave a terrace along the painted
/// edge, and a painted edge is precisely where one would be noticed.
///
/// **Negative paint is a removal.** It takes weight away without giving it to
/// anyone, so the total drops below one — and that is already the filter's
/// vocabulary for "less erosion here", the same thing switching a band off
/// does across its own altitudes. Painting all three away is how you protect
/// a lakebed or a plateau outright.
///
/// Returns the weights and their sum; [`banded`] uses the sum to fade the
/// *amount* while leaving the character alone.
pub fn zone_weights_painted(height: f32, paint: [f32; 3], p: &ErosionFilter) -> [f32; 3] {
    let base = zone_weights(height, p);
    let mut pos = [0.0f32; 3];
    let mut sum_pos = 0.0;
    for b in 0..3 {
        pos[b] = paint[b].max(0.0);
        sum_pos += pos[b];
    }
    let mut w = base;
    if sum_pos > 0.0 {
        let t = sum_pos.min(1.0);
        let inv = 1.0 / sum_pos;
        for b in 0..3 {
            w[b] = lerp(base[b], pos[b] * inv, t);
        }
    }
    for b in 0..3 {
        // `1 - neg`, so a full negative stroke removes the band entirely and a
        // half one halves it. Weights are non-negative going in and the factor
        // is in [0,1], so nothing here can go below zero.
        w[b] *= 1.0 - (-paint[b]).clamp(0.0, 1.0);
    }
    w
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0).max(EPS)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Loop bound shared with the WGSL kernel (which wants a constant one).
pub const MAX_OCTAVES: u32 = 8;

// ---- Fixed shaping constants ----------------------------------------------
// These shape the filter but aren't worth a slider: each has one value that
// works and a neighbourhood of values that look worse.

/// Cell pitch as a fraction of the stripe wavelength. Cells much wider than a
/// stripe distort the pattern; much narrower and it degenerates into grain.
const CELL_PITCH: f32 = 0.7;
/// Half-width of the cell neighbourhood we blend, in cells.
const CELL_REACH: f32 = 1.5;
/// Falloff rate of the cell weight bell curve.
const CELL_FALLOFF: f32 = 2.0;
/// Blended wave magnitudes at or above this are pushed back to unit length.
/// Renormalizing *everything* spikes the surface where the waves cancel;
/// renormalizing nothing leaves the gullies uneven — this is the trade.
const NORMALIZE_ABOVE: f32 = 0.5;
/// Stripe phase at a cell's pivot, in cycles. A quarter cycle puts the pivot
/// on the steepest part of the wave rather than on a crest.
const PIVOT_PHASE: f32 = 0.25;
/// Onset applied to each octave's own slope term (already 0..1).
const OCTAVE_ONSET: f32 = 1.25;
/// Rounding applied to the *input* height function's peaks and valleys,
/// relative to the gully rounding.
const INPUT_ROUNDING: f32 = 0.1;
/// The ridge map uses sharper onsets than the height mask so sediment lines
/// come out thin.
const RIDGE_INPUT_ONSET: f32 = 2.24;
const RIDGE_OCTAVE_ONSET: f32 = 1.5;
// The four parameters promoted out of the UI. Each is set to the value that
// measured best over its old slider range.

/// Frequency step per octave. Two is the value every octave count, rounding
/// scale and Nyquist estimate below is reasoned in; moving it mostly just
/// trades gully count against gully size, which `scale` already does.
const LACUNARITY: f32 = 2.0;
/// Amplitude falloff per octave. Below ~0.5 the fine gullies vanish, above
/// ~0.7 they overwhelm the coarse ones.
const GAIN: f32 = 0.62;
/// How firmly gullies hold the base terrain's downhill direction, as a
/// multiple of one gully's own steepness. The input slope's real magnitude is
/// discarded — only its direction is used — because an un-eroded peak rounds
/// off to no slope at all while a real one is as steep as its flanks. Low
/// values let each octave swing away from the last (tangled, leafy); high
/// values keep every octave marching downhill (combed). Measured, everything
/// from 1 to 4 looked much the same and only the near-zero end stood out — as
/// a mess.
const ASSUMED_SLOPE: f32 = 1.5;
/// How far the gullies look ahead when deciding which way is downhill, in
/// gully wavelengths. No counterpart in the original technique: it exists
/// because we read the slope off a grid instead of differentiating a smooth
/// function, so we get to choose the scale we read it at. Below ~2 the
/// streaks follow every local bump and break up; above ~3 the picture stops
/// changing, so there was nothing on the far half of the slider to choose.
const FLOW_REACH: f32 = 3.0;

/// Texels per gully wavelength below which an octave is dropped. A stripe
/// thinner than this is sampled below Nyquist and reads as scratchy noise
/// rather than as gullies.
const MIN_TEXELS_PER_GULLY: f32 = 4.0;

const EPS: f32 = 1e-6;

/// What every band shares: the gully size, the octave count derived from it,
/// and the concentration bias. Grouped rather than passed loose because they
/// travel together everywhere and the alternative was an eight-argument
/// [`sample`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shared {
    pub scale: f32,
    pub detail: f32,
    pub rounding: f32,
    pub altitude_bias: f32,
    pub octaves: u32,
}

impl Shared {
    /// The shared half of a sanitized filter, at a given map size.
    pub fn of(p: &ErosionFilter, size: u32) -> Self {
        Self {
            scale: p.scale,
            detail: p.detail,
            rounding: p.rounding,
            altitude_bias: p.altitude_bias,
            octaves: effective_octaves(size, p.scale),
        }
    }
}

/// One filter sample: the height offset to add, and the ridge map (−1 in
/// creases, +1 on ridges) that the material's sediment layer reads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilterSample {
    pub height: f32,
    pub ridge: f32,
}

/// Evaluate one band of the filter at one point.
///
/// * `uv` — position in [0,1]² map space.
/// * `height` — input height, normalized to [0,1].
/// * `grad` — input gradient (∂h/∂u, ∂h/∂v), measured at the gully scale.
/// * `scale` and `altitude_bias` — shared by the whole filter, not per band;
///   see [`ErosionFilter`].
/// * `seed` — the terrain seed; same seed, same gullies.
/// * `octaves` — how many to run; callers pass [`effective_octaves`].
///
/// `p` is a *blended* shape when it comes from [`apply`] — the three bands'
/// settings interpolated at this texel's altitude. There is exactly one
/// evaluation per texel, so there is exactly one gully system on the map, and
/// what the bands change is its character rather than its existence.
pub fn sample(
    uv: [f32; 2],
    height: f32,
    grad: [f32; 2],
    p: &ErosionShape,
    shared: Shared,
    seed: u32,
) -> FilterSample {
    let Shared {
        scale,
        detail,
        rounding,
        altitude_bias,
        octaves,
    } = shared;
    // The fade target: −1 in the valleys, +1 on the peaks. Wherever the mask
    // has closed, an octave fades to this instead of carving — which is what
    // keeps peaks pointed and stops valley floors from bulging.
    // Zero strength is a real off switch, and that has to include the ridge
    // map: left populated, it keeps the material painting alluvium down
    // gullies that are not there. The kernel takes the same early exit.
    if p.strength <= 0.0 {
        return FilterSample {
            height: 0.0,
            ridge: 0.0,
        };
    }
    let altitude = (height * 2.0 - 1.0).clamp(-1.0, 1.0);

    // Where the carving concentrates. `altitude` is already −1 at the valley
    // floors and +1 at the peaks, so this is one multiply: it is 1 at
    // mid-altitude for any bias, and swings to 0 and 2 at the ends. Clamped at
    // zero because a negative strength would carve upward.
    let bias = (1.0 + altitude_bias * altitude).max(0.0);

    let mut strength = p.strength * scale * bias;
    let mut freq = 1.0 / (scale * CELL_PITCH);
    let mut fade = altitude;
    let mut carved = 0.0;
    let mut rounding_scale = 1.0;

    let slope = (grad[0] * grad[0] + grad[1] * grad[1]).sqrt().max(EPS);
    // The foot of the ramp. Both masks read this rather than the raw slope, so
    // protected ground loses its sediment as well as its gullies — no gully,
    // no alluvium.
    let open = (slope - p.flat_guard).max(0.0);

    // Mask: 1 = this octave carves, 0 = it fades to the target instead.
    let input_rounding = rounding * INPUT_ROUNDING * p.slope_onset;
    let mut mask = ease_out(round_toe(open * p.slope_onset, input_rounding));

    // The ridge map runs the same recursion without the rounding or the gully
    // weighting, so it stays a crisp picture of where the water goes. Unlike
    // the height's fade target it starts at zero rather than at the altitude:
    // seeded from altitude, a wide flat basin reads as one enormous crease and
    // the sediment layer floods the whole thing. Starting at zero means ground
    // the recursion never opened on stays neutral, and only actual gully
    // structure registers.
    let mut ridge_mask = ease_out(open * p.slope_onset * RIDGE_INPUT_ONSET);
    let mut ridge = 0.0;

    // Only the input slope's *direction* is trusted; its magnitude is replaced
    // by an assumed one. Measuring that assumption against the gullies' own
    // steepness — which works out to exactly `strength * τ`, the same at every
    // octave — makes branching independent of `strength` and `scale`, so
    // turning erosion up carves deeper without also stirring it into a mess.
    let gully_steepness = p.strength * std::f32::consts::TAU;
    let assumed = ASSUMED_SLOPE * gully_steepness;
    let mut flow = [grad[0] / slope * assumed, grad[1] / slope * assumed];

    for octave in 0..octaves {
        let dir = normalize_or(flow, [0.0, 1.0]);
        let w = stripes(
            [uv[0] * freq, uv[1] * freq],
            dir,
            seed ^ octave.wrapping_mul(0x9e37_79b9),
        );

        // `w.across` is the wave's own gradient direction in cell space; undo
        // the `uv * freq` scaling and flip it to point downhill.
        let across = [w.across[0] * -freq, w.across[1] * -freq];
        let steepness = w.sine.abs();

        // Straight gullies: steer with the *sign* of the wave rather than its
        // value, so gullies run top-to-bottom like triangle waves and branch
        // off cleanly instead of curling at their ends.
        // (not `signum`: it returns +1 at zero, WGSL's `sign` returns 0)
        let step = if w.sine >= 0.0 { 1.0 } else { -1.0 } * strength * p.gully_weight;
        flow[0] += across[0] * step;
        flow[1] += across[1] * step;

        // Lay this octave down, faded towards the target where the mask closed.
        let faded = lerp(fade, w.cosine * p.gully_weight, mask);
        carved += faded * strength;
        fade = faded;

        // This octave's own crests and floors now join the mask, so the next
        // (smaller) octave cannot carve across them.
        let octave_rounding = rounding * rounding_scale * OCTAVE_ONSET;
        let opens = ease_out(round_toe(steepness * OCTAVE_ONSET, octave_rounding));
        mask = pow_inv(mask, detail) * opens;

        ridge = lerp(ridge, w.cosine, ridge_mask);
        ridge_mask *= ease_out(steepness * RIDGE_OCTAVE_ONSET);

        strength *= GAIN;
        freq *= LACUNARITY;
        // Rounding is specified in world size, so it grows with the frequency:
        // one setting rounds every octave by the same physical amount.
        rounding_scale *= LACUNARITY;
    }

    FilterSample {
        // No DC correction: the height offset carries an altitude-proportional
        // term that lifts peaks and drops valleys, and that lift is exactly
        // what makes eroded peaks read as pointed. The pipeline renormalizes
        // afterwards, so all it costs is a little extra contrast.
        height: carved,
        // Sediment opacity is folded in here rather than passed down to the
        // shader as its own field: the ridge map is already the thing that
        // says where alluvium goes, and scaling it by the local opacity means
        // the material needs no idea that bands exist.
        ridge: ridge * (1.0 - ridge_mask) * p.sediment,
    }
}

/// A blended stripe wave: the cosine (height), the sine (slope along the
/// stripes' normal), and that normal itself.
struct Stripes {
    cosine: f32,
    sine: f32,
    across: [f32; 2],
}

/// Directional stripe noise — the article calls this *Phacelle noise*, from
/// "phase" and "cell".
///
/// Stripes run along `dir`. Each cell of the unit lattice owns a jittered
/// pivot, and contributes a cosine/sine pair whose phase is measured from that
/// pivot; the pairs are blended over a 4×4 block of cells. Reading the blended
/// pair as a vector on the unit circle lets us restore its length, so the
/// stripes keep an even amplitude even where neighbouring cells disagree about
/// direction.
fn stripes(p: [f32; 2], dir: [f32; 2], seed: u32) -> Stripes {
    const TAU: f32 = std::f32::consts::TAU;
    // Normal to the stripes, scaled so the phase advances CELL_PITCH cycles
    // per cell — i.e. so one stripe wavelength spans 1/CELL_PITCH cells.
    let across = [-dir[1] * CELL_PITCH * TAU, dir[0] * CELL_PITCH * TAU];
    let pivot_phase = PIVOT_PHASE * TAU;

    // Weights fall off with distance and must reach zero by CELL_REACH, or
    // pivots would blink in and out at the edge of the 4×4 block. Subtracting
    // the curve's own value there is the cheapest exact way to get that.
    let floor_bias = (-CELL_FALLOFF * CELL_REACH * CELL_REACH).exp();

    let cell = [p[0].floor(), p[1].floor()];
    let frac = [p[0] - cell[0], p[1] - cell[1]];

    let mut sum = [0.0f32; 2];
    let mut weight_sum = 0.0f32;

    // −1..=2 rather than a symmetric block: with pivots jittered by up to half
    // a cell, this is the smallest neighbourhood that always contains every
    // pivot within CELL_REACH of `p`.
    for j in -1..=2 {
        for i in -1..=2 {
            let jitter = jitter2(cell[0] as i32 + i, cell[1] as i32 + j, seed);
            let to_p = [
                frac[0] - i as f32 - jitter[0],
                frac[1] - j as f32 - jitter[1],
            ];
            let d2 = to_p[0] * to_p[0] + to_p[1] * to_p[1];
            let weight = (-CELL_FALLOFF * d2).exp() - floor_bias;
            if weight <= 0.0 {
                continue;
            }
            weight_sum += weight;
            let phase = to_p[0] * across[0] + to_p[1] * across[1] + pivot_phase;
            sum[0] += phase.cos() * weight;
            sum[1] += phase.sin() * weight;
        }
    }

    let inv = 1.0 / weight_sum.max(EPS);
    let (c, s) = (sum[0] * inv, sum[1] * inv);
    // Partial restore: pairs that blended down past the threshold keep their
    // reduced length, which is what stops spikes where the waves fully cancel.
    let len = (c * c + s * s).sqrt().max(1.0 - NORMALIZE_ABOVE);
    Stripes {
        cosine: c / len,
        sine: s / len,
        across,
    }
}

/// A cell pivot's offset from its lattice point, in ±half a cell. Built from
/// the same integer lattice hash as the rest of the terrain stack, so CPU and
/// GPU agree bit for bit (float-mixing hashes do not).
fn jitter2(x: i32, y: i32, seed: u32) -> [f32; 2] {
    [
        lattice(x, y, seed) - 0.5,
        lattice(x, y, seed ^ 0x68bc_21eb) - 0.5,
    ]
}

// ---- Shaping helpers -------------------------------------------------------

fn clamp01(t: f32) -> f32 {
    t.clamp(0.0, 1.0)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Flip, square, flip back. Rises quickly but leaves the origin gently, which
/// is what keeps the mask free of creases where the input slope reaches zero —
/// a square root has the same overall shape and folds the surface there.
fn ease_out(t: f32) -> f32 {
    let v = 1.0 - clamp01(t);
    1.0 - v * v
}

/// `t`, but eased in over its first `width` and then straight — the knob that
/// turns a razor ridge or crease into a rounded one. Continuous in value and
/// slope at `width`.
fn round_toe(t: f32, width: f32) -> f32 {
    if width <= 0.0 || t >= width {
        t - 0.5 * width
    } else {
        0.5 * t * t / width
    }
}

/// `t` raised to a power about the far end instead of the near one.
fn pow_inv(t: f32, power: f32) -> f32 {
    1.0 - (1.0 - clamp01(t)).powf(power)
}

fn normalize_or(v: [f32; 2], fallback: [f32; 2]) -> [f32; 2] {
    let len = (v[0] * v[0] + v[1] * v[1]).sqrt();
    if len < EPS {
        fallback
    } else {
        [v[0] / len, v[1] / len]
    }
}

// ---- Grid application ------------------------------------------------------

/// Half-width in texels of the finite-difference stencil the input gradient
/// is read over: `flow_reach` gully wavelengths across, clamped so tiny maps
/// and tiny scales stay sane. Shared with the GPU kernel so both sample the
/// same slope.
pub fn stencil_radius(size: u32, scale: f32) -> u32 {
    // The ceiling is size/2 rather than size/4 so that it only guards against
    // a stencil wider than the map. At size/4 it bound at `scale` 0.167 —
    // a third of the way along the gully-size slider — after which the flow
    // stencil silently stopped widening with the gullies it was measuring for.
    ((scale * FLOW_REACH * 0.5 * size as f32).round() as u32).clamp(1, (size / 2).max(1))
}

/// How many octaves this map can actually resolve — every one whose stripes
/// are still wider than [`MIN_TEXELS_PER_GULLY`], up to [`MAX_OCTAVES`].
/// Anything past that lands below Nyquist and adds scratch, not gullies,
/// which is why this is derived rather than dialled: the slider it replaces
/// went dead partway along and gave no sign of where.
///
/// Callers pass the result to [`sample`], so a 256² preview and a 1024²
/// export agree on everything they can both resolve, and the export simply
/// carries further.
pub fn effective_octaves(size: u32, scale: f32) -> u32 {
    let mut texels = scale * size as f32;
    let mut n = 0;
    while n < MAX_OCTAVES && texels >= MIN_TEXELS_PER_GULLY {
        texels /= LACUNARITY;
        n += 1;
    }
    n.max(1)
}

/// Central-difference gradient over a stencil `r` texels wide, in height per
/// unit uv. Edges clamp, and the divisor follows the span actually sampled so
/// the border doesn't read as a cliff.
fn gradient_at(data: &[f32], size: u32, x: u32, y: u32, r: u32) -> [f32; 2] {
    let n = size as i32;
    let at = |x: i32, y: i32| data[(y.clamp(0, n - 1) * n + x.clamp(0, n - 1)) as usize];
    let (xi, yi, ri) = (x as i32, y as i32, r as i32);
    let span_x = ((xi + ri).min(n - 1) - (xi - ri).max(0)).max(1) as f32;
    let span_y = ((yi + ri).min(n - 1) - (yi - ri).max(0)).max(1) as f32;
    let scale = size as f32;
    [
        (at(xi + ri, yi) - at(xi - ri, yi)) / span_x * scale,
        (at(xi, yi + ri) - at(xi, yi - ri)) / span_y * scale,
    ]
}

/// Normalize a copy of `data` to [0,1] — the fade target is altitude-based, so
/// the filter needs to know where the peaks and valleys are.
fn normalized(data: &[f32]) -> Vec<f32> {
    let (mut min, mut max) = (f32::MAX, f32::MIN);
    for h in data {
        min = min.min(*h);
        max = max.max(*h);
    }
    let inv = 1.0 / (max - min).max(EPS);
    data.iter().map(|h| (h - min) * inv).collect()
}

/// Apply the filter to a whole heightmap in place — the CPU reference for the
/// WGSL kernel. Output is in normalized units (input range mapped to [0,1],
/// plus the erosion offset); callers renormalize downstream.
/// The whole per-point chain over a grid, as the kernel runs it: bedding
/// first, then gullies cut down into it. `strata` is applied to the normalized
/// input, so the gradient the filter steers off is the *terraced* surface —
/// laying the two on top of each other in the other order gives benches with
/// gullies painted across them rather than cut through them.
pub fn apply(
    data: &mut [f32],
    size: u32,
    strata: &Strata,
    params: &ErosionFilter,
    masks: &Masks,
    seed: u32,
) {
    let p = params.sanitized();
    let mut src = normalized(data);
    crate::strata::apply(&mut src, size, strata);
    let shared = Shared::of(&p, size);
    let r = stencil_radius(size, p.scale);
    let inv = 1.0 / size as f32;
    // The mask is sampled in texel-centre space (see `Masks::sample`) while
    // the filter's own `uv` runs over cell corners, so the two need different
    // divisors. They are different questions: the filter's uv only has to be a
    // consistent position to hash, the mask's has to land where the pointer
    // was.
    let mask_inv = 1.0 / (size.max(2) - 1) as f32;
    for y in 0..size {
        for x in 0..size {
            let i = (y * size + x) as usize;
            let uv = [x as f32 * inv, y as f32 * inv];
            let paint = masks.zones([x as f32 * mask_inv, y as f32 * mask_inv]);
            let grad = gradient_at(&src, size, x, y, r);
            let s = banded(src[i], paint, &p)
                .map(|shape| sample(uv, src[i], grad, &shape, shared, seed));
            data[i] = src[i] + s.map_or(0.0, |s| s.height);
        }
    }
}

/// The shape to carve this texel with: the three bands' settings interpolated
/// at this altitude. `None` where no band is live, which is a real off switch
/// and not a shape with zero in it.
///
/// The decomposition is deliberate. `live` is how much of this altitude is
/// claimed by a band that is switched on; the *character* is the average of
/// those bands alone, so switching the alpine band off does not drag the
/// montane band's numbers toward zero and change what its gullies look like.
/// The *amount* is then scaled by `live`, so the carving fades out across the
/// crossfade instead of ending on a contour. All three on gives `live == 1`
/// and the plain weighted average, which is the case every existing scene is
/// in.
fn banded(height: f32, paint: [f32; 3], p: &ErosionFilter) -> Option<ErosionShape> {
    let w = zone_weights_painted(height, paint, p);
    let mut shape = ErosionShape::ZERO;
    let mut live = 0.0;
    for (b, zone) in p.zones.iter().enumerate() {
        // Zero, not an epsilon: `smoothstep` saturates *exactly*, so outside
        // the crossfade a band's weight is 0.0 and this skips it.
        if !zone.on || w[b] <= 0.0 {
            continue;
        }
        shape.accumulate(&zone.shape, w[b]);
        live += w[b];
    }
    if live <= 0.0 {
        return None;
    }
    let mut out = shape.scaled(1.0 / live);
    out.strength *= live;
    Some(out)
}

/// Ridge map for the whole grid: −1 in creases, +1 on ridges. Kept separate so
/// the height path pays nothing when nothing wants sediment.
pub fn ridge_map(
    data: &[f32],
    size: u32,
    strata: &Strata,
    params: &ErosionFilter,
    masks: &Masks,
    seed: u32,
) -> Vec<f32> {
    let p = params.sanitized();
    let mut src = normalized(data);
    crate::strata::apply(&mut src, size, strata);
    let shared = Shared::of(&p, size);
    let r = stencil_radius(size, p.scale);
    let inv = 1.0 / size as f32;
    let mask_inv = 1.0 / (size.max(2) - 1) as f32;
    let mut out = vec![0.0; (size * size) as usize];
    for y in 0..size {
        for x in 0..size {
            let i = (y * size + x) as usize;
            let uv = [x as f32 * inv, y as f32 * inv];
            let paint = masks.zones([x as f32 * mask_inv, y as f32 * mask_inv]);
            let grad = gradient_at(&src, size, x, y, r);
            out[i] = banded(src[i], paint, &p).map_or(0.0, |shape| {
                sample(uv, src[i], grad, &shape, shared, seed).ridge
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// These exercise the filter, so the bedding operator that shares its pass
    /// is turned off.
    fn no_beds() -> Strata {
        Strata {
            amount: 0.0,
            ..Strata::default()
        }
    }

    // Unpainted forms of the three entry points, shadowing the glob import
    // above. Almost every test here predates painting and is about something
    // else; threading an empty mask through each one would add a wrong-looking
    // argument to fifty call sites and hide the handful of tests that are
    // actually about paint. Those call `super::` directly.
    fn apply(data: &mut [f32], size: u32, strata: &Strata, params: &ErosionFilter, seed: u32) {
        super::apply(data, size, strata, params, &Masks::blank(), seed)
    }
    fn ridge_map(
        data: &[f32],
        size: u32,
        strata: &Strata,
        params: &ErosionFilter,
        seed: u32,
    ) -> Vec<f32> {
        super::ridge_map(data, size, strata, params, &Masks::blank(), seed)
    }
    fn banded(height: f32, p: &ErosionFilter) -> Option<ErosionShape> {
        super::banded(height, [0.0; 3], p)
    }
    use crate::terrain::{generate_raw, NoiseParams};

    /// A smooth base — the filter's job is to *supply* the fine relief, so
    /// the tests give it terrain that has none.
    fn base(size: u32) -> Vec<f32> {
        normalized(&generate_raw(
            size,
            &NoiseParams {
                octaves: 3,
                ..NoiseParams::default()
            },
        ))
    }

    #[test]
    fn deterministic() {
        let (mut a, mut b) = (base(96), base(96));
        apply(&mut a, 96, &no_beds(), &ErosionFilter::default(), 7);
        apply(&mut b, 96, &no_beds(), &ErosionFilter::default(), 7);
        assert_eq!(a, b);
    }

    #[test]
    fn seed_changes_the_gullies() {
        let (mut a, mut b) = (base(96), base(96));
        apply(&mut a, 96, &no_beds(), &ErosionFilter::default(), 1);
        apply(&mut b, 96, &no_beds(), &ErosionFilter::default(), 2);
        assert_ne!(a, b);
    }

    #[test]
    fn zero_strength_is_a_no_op() {
        let before = base(64);
        let mut after = before.clone();
        apply(&mut after, 64, &no_beds(), &ErosionFilter::off(), 0);
        for (a, b) in before.iter().zip(after.iter()) {
            assert!((a - b).abs() < 1e-6, "{a} != {b}");
        }
    }

    #[test]
    fn output_stays_finite_and_bounded() {
        let mut d = base(128);
        apply(&mut d, 128, &no_beds(), &ErosionFilter::default(), 3);
        assert!(d.iter().all(|h| h.is_finite()));
        // The offset is bounded by `strength * scale * Σgainⁱ` either way,
        // around an input that lives in [0,1].
        assert!(d.iter().all(|h| (-0.3..=1.3).contains(h)), "range blew up");
    }

    #[test]
    fn erosion_adds_fine_relief() {
        let before = base(256);
        let mut after = before.clone();
        apply(&mut after, 256, &no_beds(), &ErosionFilter::default(), 5);
        let rough = |d: &[f32]| -> f64 {
            let mut r = 0.0;
            for y in 0..255usize {
                for x in 0..255usize {
                    let h = d[y * 256 + x] as f64;
                    r += (h - d[y * 256 + x + 1] as f64).abs();
                }
            }
            r
        };
        assert!(
            rough(&after) > rough(&before) * 1.15,
            "erosion did not add relief: {} -> {}",
            rough(&before),
            rough(&after)
        );
    }

    #[test]
    fn offset_respects_its_own_budget() {
        // Every point moves by at most Σ strengthᵢ — the bound the UI's
        // strength slider implicitly promises. With every band at the same
        // shape the weights sum to one, so the bound is the single-band one.
        let p = ErosionFilter::default();
        let before = base(128);
        let mut after = before.clone();
        apply(&mut after, 128, &no_beds(), &p, 11);
        let mut budget = 0.0;
        let mut s = p.zones[MONTANE].shape.strength * p.scale;
        for _ in 0..effective_octaves(128, p.scale) {
            budget += s;
            s *= GAIN;
        }
        let worst = before
            .iter()
            .zip(after.iter())
            .fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
        assert!(worst <= budget * 1.001, "moved {worst}, budget {budget}");
        assert!(worst > budget * 0.3, "barely moved: {worst} of {budget}");
    }

    #[test]
    fn octaves_follow_what_the_map_can_resolve() {
        let p = ErosionFilter::default().scale;
        // Never over the loop bound, never fewer than one, and monotonic in
        // resolution — doubling the map can only ever add detail.
        let counts: Vec<u32> = [16u32, 64, 256, 512, 1024, 4096]
            .iter()
            .map(|s| effective_octaves(*s, p))
            .collect();
        assert!(
            counts.iter().all(|n| (1..=MAX_OCTAVES).contains(n)),
            "{counts:?}"
        );
        assert!(counts.windows(2).all(|w| w[1] >= w[0]), "{counts:?}");
        assert!(
            counts[0] < counts[counts.len() - 1],
            "resolution never mattered"
        );
        // And a map coarse and large enough saturates at the loop bound.
        assert_eq!(effective_octaves(4096, 0.5), MAX_OCTAVES);
        // Coarser gullies resolve for longer: scale is the count control now.
        assert!(effective_octaves(256, 0.4) > effective_octaves(256, p));
    }

    /// The whole point of pruning: a document that predates the current field
    /// set still loads, filling the gaps from `Default` rather than failing
    /// and taking the autosave with it. Now it also predates the *bands*, so
    /// its one flat parameter set has to land in all three of them — anything
    /// less silently resets a saved scene's erosion.
    #[test]
    fn documents_from_an_older_field_set_still_load() {
        let json = r#"{"strength":0.9,"scale":0.2,"octaves":6,"gain":0.5,
                       "lacunarity":2.0,"ridge_rounding":0.3,"crease_rounding":0.1,
                       "flow_reach":2.0,"assumed_slope":1.0}"#;
        let p: ErosionFilter = serde_json::from_str(json).unwrap();
        // The gully size was a shape field then and is a filter field now,
        // so the migration has to move it as well as fan it out.
        assert_eq!(p.scale, 0.2);
        for (b, z) in p.zones.iter().enumerate() {
            assert!(z.on, "band {b} arrived switched off");
            assert_eq!(z.shape.strength, 0.9, "band {b}");
            // Dropped fields are gone; what they don't name comes from Default.
            assert_eq!(z.shape.gully_weight, ErosionShape::default().gully_weight);
            assert_eq!(z.shape.sediment, ErosionShape::default().sediment);
        }
        assert_eq!(p.treeline, ErosionFilter::default().treeline);
        // …and it re-serializes in the current shape, so loading and saving
        // migrates the file rather than leaving it on the old wire format.
        let round: ErosionFilter =
            serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(round, p);
    }

    /// Nothing in the transition may add or remove carving: the three weights
    /// have to sum to exactly one at every altitude, including outside [0,1]
    /// (the bedding operator can push the input past both ends) and for
    /// degenerate lines.
    #[test]
    fn the_bands_partition_the_hillside() {
        let cases = [
            ErosionFilter::default(),
            // Lines together — no montane band at all.
            ErosionFilter {
                treeline: 0.5,
                snowline: 0.5,
                ..ErosionFilter::default()
            },
            // Blend wider than the gap between them, so both ramps overlap.
            ErosionFilter {
                treeline: 0.45,
                snowline: 0.55,
                blend: 0.35,
                ..ErosionFilter::default()
            },
            // Out of order on the way in — sanitizing has to fix it.
            ErosionFilter {
                treeline: 0.8,
                snowline: 0.2,
                ..ErosionFilter::default()
            },
        ];
        for (c, p) in cases.iter().map(|p| p.sanitized()).enumerate() {
            for i in -20..=120 {
                let h = i as f32 / 100.0;
                let w = zone_weights(h, &p);
                let sum: f32 = w.iter().sum();
                assert!(
                    (sum - 1.0).abs() < 1e-6,
                    "case {c} at {h}: weights {w:?} sum to {sum}"
                );
                assert!(w.iter().all(|v| *v >= 0.0), "case {c} at {h}: {w:?}");
            }
        }
    }

    /// A band switched off must leave its own altitudes with the shape they
    /// came in with, and must not disturb the others.
    #[test]
    fn switching_a_band_off_spares_its_own_altitudes() {
        let size = 128;
        let src = base(size);
        let all_on = ErosionFilter::default();
        let mut no_alpine = all_on;
        no_alpine.zones[ALPINE].on = false;

        let (mut a, mut b) = (src.clone(), src.clone());
        apply(&mut a, size, &no_beds(), &all_on, 5);
        apply(&mut b, size, &no_beds(), &no_alpine, 5);

        // Split the map by the band each texel belongs to and compare the two
        // runs within each. `src` is already normalized, so it is the same
        // altitude the weights are read at.
        let mut peak_moved = 0.0f32;
        let mut low_moved = 0.0f32;
        for i in 0..src.len() {
            let w = zone_weights(src[i], &all_on);
            let d = (a[i] - b[i]).abs();
            if w[ALPINE] > 0.99 {
                peak_moved = peak_moved.max(d);
            } else if w[LOWLAND] > 0.99 {
                low_moved = low_moved.max(d);
            }
        }
        assert!(
            peak_moved > 1e-3,
            "the alpine band did nothing: {peak_moved}"
        );
        assert!(
            low_moved < 1e-6,
            "switching the alpine band off moved the lowlands by {low_moved}"
        );
    }

    /// Three identical bands are the filter as it was before it had any, so
    /// the band machinery must be invisible at that setting. Under the
    /// per-texel parameter blend that is nearly exact rather than exact: the
    /// weights sum to one but are summed in floating point, so the blended
    /// shape can miss by an ulp.
    #[test]
    fn identical_bands_are_the_unbanded_filter() {
        let p = ErosionFilter::default().sanitized();
        for i in -20..=120 {
            let h = i as f32 / 100.0;
            let got = banded(h, &p).expect("every altitude is live");
            let want = p.zones[MONTANE].shape;
            for (name, a, b) in [
                ("strength", got.strength, want.strength),
                ("gully_weight", got.gully_weight, want.gully_weight),
                ("slope_onset", got.slope_onset, want.slope_onset),
                ("flat_guard", got.flat_guard, want.flat_guard),
                ("sediment", got.sediment, want.sediment),
            ] {
                assert!((a - b).abs() < 1e-6, "{name} at {h}: {a} != {b}");
            }
        }
    }

    /// Switching a band off must fade the *amount* to nothing over that band
    /// without dragging the other bands' character toward zero on the way —
    /// which is the failure mode a naive weighted average would have.
    #[test]
    fn an_off_band_fades_the_amount_not_the_character() {
        let mut p = ErosionFilter::default();
        p.zones[ALPINE].shape.slope_onset = 1.9;
        p.zones[ALPINE].on = false;
        let p = p.sanitized();

        // Deep in the montane band, nothing has changed at all.
        let mid = banded((p.treeline + p.snowline) * 0.5, &p).expect("montane is live");
        assert!((mid.strength - p.zones[MONTANE].shape.strength).abs() < 1e-6);
        assert!((mid.slope_onset - p.zones[MONTANE].shape.slope_onset).abs() < 1e-6);

        // Deep in the alpine band, nothing is carved at all.
        assert!(banded(1.0, &p).is_none(), "the off band still carved");

        // And in the crossfade the strength falls away while the character
        // stays exactly the live band's — not a blend toward the dead one.
        let edge = banded(p.snowline, &p).expect("half the crossfade is live");
        assert!(
            (edge.slope_onset - p.zones[MONTANE].shape.slope_onset).abs() < 1e-6,
            "the dead band bled its coverage in: {}",
            edge.slope_onset
        );
        assert!(
            edge.strength < p.zones[MONTANE].shape.strength * 0.75,
            "the amount did not fade: {}",
            edge.strength
        );
    }

    /// Bands are worth having only if they actually carve differently.
    #[test]
    fn bands_can_disagree() {
        let size = 128;
        let src = base(size);
        let mut split = ErosionFilter::default();
        split.zones[LOWLAND].shape = ErosionShape {
            strength: 0.15,
            flat_guard: 1.2,
            gully_weight: 0.1,
            ..ErosionShape::default()
        };
        split.zones[ALPINE].shape = ErosionShape {
            strength: 1.4,
            slope_onset: 0.8,
            gully_weight: 1.0,
            ..ErosionShape::default()
        };
        let (mut flat, mut banded_out) = (src.clone(), src.clone());
        apply(&mut flat, size, &no_beds(), &ErosionFilter::default(), 9);
        apply(&mut banded_out, size, &no_beds(), &split, 9);

        let mut peaks = 0.0f32;
        let mut lowlands = 0.0f32;
        let base_p = ErosionFilter::default();
        for i in 0..src.len() {
            let w = zone_weights(src[i], &base_p);
            let d = (flat[i] - banded_out[i]).abs();
            if w[ALPINE] > 0.99 {
                peaks = peaks.max(d);
            } else if w[LOWLAND] > 0.99 {
                lowlands = lowlands.max(d);
            }
        }
        assert!(peaks > 1e-3 && lowlands > 1e-3, "{peaks} / {lowlands}");
    }

    /// The one property the whole banding scheme rests on, now that paint can
    /// move the weights: they still sum to one. A sum that sagged anywhere
    /// would put a terrace along that contour — and with paint the contour is
    /// wherever the user's hand went, which is the worst possible place for
    /// one to appear.
    #[test]
    fn paint_never_breaks_the_partition() {
        let p = ErosionFilter::default().sanitized();
        let cases = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            [0.4, 0.9, 0.2],
            [0.6, -0.3, 0.0],
        ];
        for paint in cases {
            for step in 0..=40 {
                let h = step as f32 / 40.0;
                let w = zone_weights_painted(h, paint, &p);
                assert!(w.iter().all(|v| *v >= 0.0), "negative weight at {h}");
                // Removal is the only thing allowed to take the sum below one.
                let removed: f32 = paint.iter().map(|v| (-v).clamp(0.0, 1.0)).sum();
                let sum: f32 = w.iter().sum();
                assert!(
                    sum <= 1.0 + 1e-5 && (removed > 0.0 || (sum - 1.0).abs() < 1e-5),
                    "weights sum to {sum} at height {h} for paint {paint:?}"
                );
            }
        }
    }

    /// Painting a band claims the ground for *that* band, rather than adding
    /// it alongside whatever the altitude already chose. Painting alpine down
    /// at sea level has to give alpine's character, not the average of alpine
    /// and lowland.
    #[test]
    fn painting_a_band_overrides_the_altitude_rather_than_joining_it() {
        let p = ErosionFilter::default().sanitized();
        let low = 0.05;
        assert!(
            zone_weights(low, &p)[LOWLAND] > 0.99,
            "test needs a lowland"
        );
        let mut paint = [0.0; 3];
        paint[ALPINE] = 1.0;
        let w = zone_weights_painted(low, paint, &p);
        assert!(w[ALPINE] > 0.99, "alpine did not take the ground: {w:?}");
        assert!(w[LOWLAND] < 0.01, "lowland kept a share: {w:?}");
    }

    /// Half a stroke is half an override — the correction is continuous, so
    /// there is no edge at the brush's rim beyond the brush's own falloff.
    #[test]
    fn a_partial_stroke_is_a_partial_override() {
        let p = ErosionFilter::default().sanitized();
        let mut paint = [0.0; 3];
        paint[ALPINE] = 0.5;
        let w = zone_weights_painted(0.05, paint, &p);
        assert!((w[ALPINE] - 0.5).abs() < 1e-5, "{w:?}");
        assert!((w[LOWLAND] - 0.5).abs() < 1e-5, "{w:?}");
    }

    /// Painting a band *away* removes weight without handing it to anyone, so
    /// the total drops — which the filter already reads as "less erosion
    /// here". Painting all three away is an off switch you can draw.
    #[test]
    fn painting_every_band_away_stops_the_filter() {
        let p = ErosionFilter::default().sanitized();
        for step in 0..=10 {
            let h = step as f32 / 10.0;
            assert!(
                super::banded(h, [-1.0; 3], &p).is_none(),
                "erosion survived being painted out at height {h}"
            );
        }
        // And a shape that is still live carves less than the same shape was.
        let full = super::banded(0.5, [0.0; 3], &p).expect("live");
        let half = super::banded(0.5, [-0.5; 3], &p).expect("still live");
        assert!(half.strength < full.strength * 0.75);
        assert!(
            (half.gully_weight - full.gully_weight).abs() < 1e-5,
            "removal should fade the amount, not change the character"
        );
    }

    /// And the whole thing has to reduce to what it was. An unpainted document
    /// must take the exact same path it took before this feature existed.
    #[test]
    fn an_unpainted_map_is_bit_identical_to_the_unpainted_filter() {
        let size = 96;
        let mut painted = base(size);
        let mut plain = painted.clone();
        let p = ErosionFilter::default();
        super::apply(&mut painted, size, &no_beds(), &p, &Masks::blank(), 4);
        apply(&mut plain, size, &no_beds(), &p, 4);
        assert_eq!(painted, plain);
    }

    /// End to end: a stroke on one band changes the ground under it and
    /// leaves the rest of the map alone.
    #[test]
    fn a_stroke_reaches_the_terrain_under_it_and_no_further() {
        use crate::paint::{Brush, PaintTarget, Stroke};
        let size = 128;
        let plain_p = ErosionFilter::default();
        let mut plain = base(size);
        apply(&mut plain, size, &no_beds(), &plain_p, 6);

        // A band that carves very differently from the others, painted over
        // one corner.
        let mut p = plain_p;
        p.zones[ALPINE].shape.strength = 2.4;
        p.zones[ALPINE].shape.gully_weight = 1.0;
        let masks = crate::paint::rasterize(&[Stroke {
            target: PaintTarget::Zone(ALPINE as u8),
            brush: Brush {
                radius: 0.12,
                hardness: 0.5,
                flow: 1.0,
            },
            points: vec![[0.2, 0.2]],
        }]);
        let mut painted = base(size);
        super::apply(&mut painted, size, &no_beds(), &p, &masks, 6);

        let at = |d: &[f32], u: f32, v: f32| {
            let x = (u * (size - 1) as f32) as usize;
            let y = (v * (size - 1) as f32) as usize;
            d[y * size as usize + x]
        };
        assert!(
            (at(&painted, 0.2, 0.2) - at(&plain, 0.2, 0.2)).abs() > 1e-4,
            "the painted corner did not change"
        );
        assert!(
            (at(&painted, 0.85, 0.85) - at(&plain, 0.85, 0.85)).abs() < 1e-6,
            "a corner nobody painted changed"
        );
    }

    #[test]
    fn ridge_map_is_signed_and_covers_both_ends() {
        let d = base(128);
        let rm = ridge_map(&d, 128, &no_beds(), &ErosionFilter::default(), 2);
        assert!(rm.iter().all(|v| (-1.001..=1.001).contains(v)));
        assert!(rm.iter().any(|v| *v < -0.3), "no creases");
        assert!(rm.iter().any(|v| *v > 0.3), "no ridges");
    }

    #[test]
    fn stripes_keep_their_amplitude() {
        // Along a fixed direction neighbouring cells stay coherent, so the
        // partial renormalization should hold the pair at unit length.
        let dir = [0.6, 0.8];
        let mut sum = 0.0;
        let n = 256;
        for i in 0..n {
            let w = stripes([i as f32 * 0.37, i as f32 * 0.11], dir, 1);
            let len = (w.cosine * w.cosine + w.sine * w.sine).sqrt();
            // Never over unit length. Below the normalization threshold the
            // pair keeps its reduced length on purpose, so there is no floor.
            assert!((0.0..=1.0001).contains(&len), "magnitude {len}");
            sum += len;
        }
        let mean = sum / n as f32;
        assert!(mean > 0.7, "mean stripe magnitude only {mean}");
    }

    #[test]
    fn sanitize_tames_hostile_params() {
        let p = ErosionFilter {
            zones: [ErosionZone {
                on: true,
                shape: ErosionShape {
                    strength: f32::INFINITY,
                    gully_weight: 12.0,
                    slope_onset: 0.0,
                    flat_guard: -1.0,
                    sediment: -3.0,
                },
            }; 3],
            treeline: f32::NAN,
            snowline: -4.0,
            blend: 0.0,
            altitude_bias: f32::NAN,
            scale: 0.0,
            detail: 0.0,
            rounding: -1.0,
        }
        .sanitized();
        let s = p.zones[MONTANE].shape;
        assert!(p.scale > 0.0 && s.strength.is_finite());
        assert!(p.snowline >= p.treeline && p.blend > 0.0);
        assert!(effective_octaves(64, p.scale) <= MAX_OCTAVES);
        let mut d = base(64);
        apply(&mut d, 64, &no_beds(), &p, 0);
        assert!(d.iter().all(|h| h.is_finite()));
    }

    /// Ground gentler than the guard must come out *exactly* unchanged in
    /// shape — not nearly. The filter's height offset does not vanish with the
    /// mask (it fades to the altitude target instead), so what is asserted is
    /// that the offset carries no gully structure: a constant lift plus a
    /// smooth function of height, which the downstream renormalisation undoes.
    #[test]
    fn flat_ground_keeps_its_shape() {
        let size = 128;
        // A gentle ramp: slope well inside any sensible guard.
        let mut plain: Vec<f32> = (0..size * size)
            .map(|i| (i % size) as f32 / size as f32 * 0.05)
            .collect();
        let p = ErosionFilter::uniform(ErosionShape {
            flat_guard: 1.5,
            ..ErosionShape::default()
        });
        let before = plain.clone();
        apply(&mut plain, size, &no_beds(), &p, 4);

        // Renormalise both and compare: a constant lift and a monotone
        // contrast curve survive, gullies do not.
        let norm = |v: &mut Vec<f32>| {
            let (mut lo, mut hi) = (f32::MAX, f32::MIN);
            for h in v.iter() {
                lo = lo.min(*h);
                hi = hi.max(*h);
            }
            for h in v.iter_mut() {
                *h = (*h - lo) / (hi - lo).max(1e-9);
            }
        };
        let (mut a, mut b) = (before, plain);
        norm(&mut a);
        norm(&mut b);
        let worst = a
            .iter()
            .zip(&b)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0f32, f32::max);
        assert!(worst < 5e-3, "the guard let {worst:.4} of gully through");
    }

    /// …and it is a guard, not an off switch: steep ground still erodes.
    #[test]
    fn the_guard_leaves_the_steep_ground_alone() {
        let before = base(128);
        let mut guarded = before.clone();
        apply(
            &mut guarded,
            128,
            &no_beds(),
            &ErosionFilter::uniform(ErosionShape {
                flat_guard: 1.5,
                ..ErosionShape::default()
            }),
            4,
        );
        let changed = before
            .iter()
            .zip(&guarded)
            .filter(|(a, b)| (*a - *b).abs() > 0.02)
            .count();
        assert!(
            changed > before.len() / 20,
            "the guard suppressed everything ({changed} texels moved)"
        );
    }
}
