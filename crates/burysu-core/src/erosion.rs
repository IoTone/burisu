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

use crate::strata::Strata;
use crate::terrain::lattice;

/// Artist-facing controls — and *only* those. Seven, all visible in the
/// Terrain Lab, no collapsed "advanced" drawer.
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
/// dispatch. `#[serde(default)]` is on the struct, not the fields, so a
/// document written against an older or newer field set still loads.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ErosionFilter {
    /// Depth of the carving, in gully-wavelength units — the height offset is
    /// `strength * scale`, so gully *steepness* holds still when `scale` moves.
    pub strength: f32,
    /// Wavelength of the coarsest gullies, as a fraction of the map width.
    /// Also sets how many octaves resolve, so this is the size *and* the
    /// count control.
    pub scale: f32,
    /// How far fine gullies spread off the steep faces. Lower keeps fine
    /// detail on steep ground only; higher lets it creep everywhere.
    pub detail: f32,
    /// Share of each octave that is gully rather than inherited ridge shape.
    /// Below 1 the peaks stay pointed — the article's "gully weight" trade.
    pub gully_weight: f32,
    /// Softens crests and gully floors alike (0 = razor sharp). The technique
    /// allows separate values for the two; measured over their ranges they
    /// were the two weakest controls in the filter, so they share one slider.
    pub rounding: f32,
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
    /// Opacity of the sediment the material deposits along the gully floors
    /// — the pale alluvium that makes a mountainside read as eroded even
    /// where the geometry is subtle. 0 turns it off; the ridge map that
    /// places it is computed either way, since the height path needs it.
    pub sediment: f32,
}

impl Default for ErosionFilter {
    fn default() -> Self {
        Self {
            strength: 0.7,
            scale: 0.11,
            detail: 1.5,
            gully_weight: 0.6,
            rounding: 0.2,
            slope_onset: 0.25,
            // Zero is exactly the identity — `max(slope - 0, 0) == slope` — so
            // every document and every parity case written before this field
            // existed is bit-identical.
            flat_guard: 0.0,
            altitude_bias: 0.0,
            sediment: 0.55,
        }
    }
}

impl ErosionFilter {
    /// Clamp to the ranges the kernel is defined on. Applied before every
    /// dispatch, so a hand-edited document (or a stray REPL line) can't hand
    /// the GPU a divergent loop or a zero divisor.
    pub fn sanitized(&self) -> Self {
        let f = |v: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { lo };
        Self {
            strength: f(self.strength, 0.0, 2.0),
            scale: f(self.scale, 0.01, 1.0),
            detail: f(self.detail, 0.2, 6.0),
            gully_weight: f(self.gully_weight, 0.0, 1.0),
            rounding: f(self.rounding, 0.0, 1.0),
            slope_onset: f(self.slope_onset, 0.05, 8.0),
            flat_guard: f(self.flat_guard, 0.0, 4.0),
            altitude_bias: f(self.altitude_bias, -1.0, 1.0),
            sediment: f(self.sediment, 0.0, 1.0),
        }
    }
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

/// One filter sample: the height offset to add, and the ridge map (−1 in
/// creases, +1 on ridges) that the material's sediment layer reads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilterSample {
    pub height: f32,
    pub ridge: f32,
}

/// Evaluate the filter at one point.
///
/// * `uv` — position in [0,1]² map space.
/// * `height` — input height, normalized to [0,1].
/// * `grad` — input gradient (∂h/∂u, ∂h/∂v), measured at the gully scale.
/// * `seed` — the terrain seed; same seed, same gullies.
/// * `octaves` — how many to run; callers pass [`effective_octaves`].
pub fn sample(
    uv: [f32; 2],
    height: f32,
    grad: [f32; 2],
    p: &ErosionFilter,
    octaves: u32,
    seed: u32,
) -> FilterSample {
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
    let bias = (1.0 + p.altitude_bias * altitude).max(0.0);

    let mut strength = p.strength * p.scale * bias;
    let mut freq = 1.0 / (p.scale * CELL_PITCH);
    let mut fade = altitude;
    let mut carved = 0.0;
    let mut rounding_scale = 1.0;

    let slope = (grad[0] * grad[0] + grad[1] * grad[1]).sqrt().max(EPS);
    // The foot of the ramp. Both masks read this rather than the raw slope, so
    // protected ground loses its sediment as well as its gullies — no gully,
    // no alluvium.
    let open = (slope - p.flat_guard).max(0.0);

    // Mask: 1 = this octave carves, 0 = it fades to the target instead.
    let input_rounding = p.rounding * INPUT_ROUNDING * p.slope_onset;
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
        let octave_rounding = p.rounding * rounding_scale * OCTAVE_ONSET;
        let opens = ease_out(round_toe(steepness * OCTAVE_ONSET, octave_rounding));
        mask = pow_inv(mask, p.detail) * opens;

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
        ridge: ridge * (1.0 - ridge_mask),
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
pub fn stencil_radius(size: u32, params: &ErosionFilter) -> u32 {
    // The ceiling is size/2 rather than size/4 so that it only guards against
    // a stencil wider than the map. At size/4 it bound at `scale` 0.167 —
    // a third of the way along the gully-size slider — after which the flow
    // stencil silently stopped widening with the gullies it was measuring for.
    ((params.scale * FLOW_REACH * 0.5 * size as f32).round() as u32).clamp(1, (size / 2).max(1))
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
pub fn effective_octaves(size: u32, params: &ErosionFilter) -> u32 {
    let mut texels = params.scale * size as f32;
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
pub fn apply(data: &mut [f32], size: u32, strata: &Strata, params: &ErosionFilter, seed: u32) {
    let p = params.sanitized();
    let octaves = effective_octaves(size, &p);
    let mut src = normalized(data);
    crate::strata::apply(&mut src, size, strata);
    let r = stencil_radius(size, &p);
    let inv = 1.0 / size as f32;
    for y in 0..size {
        for x in 0..size {
            let i = (y * size + x) as usize;
            let grad = gradient_at(&src, size, x, y, r);
            let s = sample(
                [x as f32 * inv, y as f32 * inv],
                src[i],
                grad,
                &p,
                octaves,
                seed,
            );
            data[i] = src[i] + s.height;
        }
    }
}

/// Ridge map for the whole grid: −1 in creases, +1 on ridges. Kept separate so
/// the height path pays nothing when nothing wants sediment.
pub fn ridge_map(
    data: &[f32],
    size: u32,
    strata: &Strata,
    params: &ErosionFilter,
    seed: u32,
) -> Vec<f32> {
    let p = params.sanitized();
    let octaves = effective_octaves(size, &p);
    let mut src = normalized(data);
    crate::strata::apply(&mut src, size, strata);
    let r = stencil_radius(size, &p);
    let inv = 1.0 / size as f32;
    let mut out = vec![0.0; (size * size) as usize];
    for y in 0..size {
        for x in 0..size {
            let i = (y * size + x) as usize;
            let grad = gradient_at(&src, size, x, y, r);
            let uv = [x as f32 * inv, y as f32 * inv];
            out[i] = sample(uv, src[i], grad, &p, octaves, seed).ridge;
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
        apply(
            &mut after,
            64,
            &no_beds(),
            &ErosionFilter {
                strength: 0.0,
                ..Default::default()
            },
            0,
        );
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
        // strength slider implicitly promises.
        let p = ErosionFilter::default();
        let before = base(128);
        let mut after = before.clone();
        apply(&mut after, 128, &no_beds(), &p, 11);
        let mut budget = 0.0;
        let mut s = p.strength * p.scale;
        for _ in 0..effective_octaves(128, &p) {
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
        let p = ErosionFilter::default();
        // Never over the loop bound, never fewer than one, and monotonic in
        // resolution — doubling the map can only ever add detail.
        let counts: Vec<u32> = [16u32, 64, 256, 512, 1024, 4096]
            .iter()
            .map(|s| effective_octaves(*s, &p))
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
        let huge = ErosionFilter { scale: 0.5, ..p };
        assert_eq!(effective_octaves(4096, &huge), MAX_OCTAVES);
        // Coarser gullies resolve for longer: scale is the count control now.
        let coarse = ErosionFilter { scale: 0.4, ..p };
        assert!(effective_octaves(256, &coarse) > effective_octaves(256, &p));
    }

    /// The whole point of pruning: a document that predates the current field
    /// set still loads, filling the gaps from `Default` rather than failing
    /// and taking the autosave with it.
    #[test]
    fn documents_from_an_older_field_set_still_load() {
        let json = r#"{"strength":0.9,"scale":0.2,"octaves":6,"gain":0.5,
                       "lacunarity":2.0,"ridge_rounding":0.3,"crease_rounding":0.1,
                       "flow_reach":2.0,"assumed_slope":1.0}"#;
        let p: ErosionFilter = serde_json::from_str(json).unwrap();
        assert_eq!(p.strength, 0.9);
        assert_eq!(p.scale, 0.2);
        // Dropped fields are gone; everything they don't name comes from Default.
        assert_eq!(p.rounding, ErosionFilter::default().rounding);
        assert_eq!(p.sediment, ErosionFilter::default().sediment);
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
            strength: f32::INFINITY,
            scale: 0.0,
            detail: 0.0,
            gully_weight: 12.0,
            rounding: -1.0,
            slope_onset: 0.0,
            flat_guard: -1.0,
            altitude_bias: f32::NAN,
            sediment: -3.0,
        }
        .sanitized();
        assert!(p.scale > 0.0 && p.strength.is_finite());
        assert!(effective_octaves(64, &p) <= MAX_OCTAVES);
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
        let p = ErosionFilter {
            flat_guard: 1.5,
            ..ErosionFilter::default()
        };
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
            &ErosionFilter {
                flat_guard: 1.5,
                ..ErosionFilter::default()
            },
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
