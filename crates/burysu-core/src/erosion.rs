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

use crate::terrain::lattice;

/// Artist-facing controls. Every field is safe to animate per-frame; the
/// kernel re-reads them each dispatch.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ErosionFilter {
    /// Depth of the carving, in gully-wavelength units — the height offset is
    /// `strength * scale`, so gully *steepness* holds still when `scale` moves.
    pub strength: f32,
    /// Wavelength of the coarsest gullies, as a fraction of the map width.
    pub scale: f32,
    /// Number of gully octaves; each is `lacunarity`× smaller.
    pub octaves: u32,
    /// Amplitude falloff per octave.
    pub gain: f32,
    /// Frequency step per octave.
    pub lacunarity: f32,
    /// How far fine gullies spread off the steep faces. Lower keeps fine
    /// detail on steep ground only; higher lets it creep everywhere.
    pub detail: f32,
    /// Share of each octave that is gully rather than inherited ridge shape.
    /// Below 1 the peaks stay pointed — the article's "gully weight" trade.
    pub gully_weight: f32,
    /// Softens ridge crests (0 = razor sharp).
    pub ridge_rounding: f32,
    /// Softens gully floors — the look of sediment settling in them.
    pub crease_rounding: f32,
    /// Input steepness at which erosion reaches full strength. Lower lets
    /// erosion creep onto flatter ground.
    pub slope_onset: f32,
    /// How far the gullies look ahead when deciding which way is downhill,
    /// in gully wavelengths. This one has no counterpart in the original
    /// technique — it exists because we read the slope off a grid instead of
    /// differentiating a smooth function, so we get to choose the scale we
    /// read it at. Small values follow every local bump and break the streaks
    /// up; larger ones follow the mountain and let a gully run its whole face.
    pub flow_reach: f32,
    /// Opacity of the sediment the material deposits along the gully floors
    /// — the pale alluvium that makes a mountainside read as eroded even
    /// where the geometry is subtle. 0 turns it off; the ridge map that
    /// places it is computed either way, since the height path needs it.
    pub sediment: f32,
    /// How firmly gullies hold the base terrain's downhill direction, as a
    /// multiple of one gully's own steepness. The input slope's real magnitude
    /// is discarded — only its direction is used — because an un-eroded peak
    /// rounds off to no slope at all while a real one is as steep as its
    /// flanks. Low values let each octave swing away from the last (tangled,
    /// leafy); high values keep every octave marching downhill (combed).
    pub assumed_slope: f32,
}

impl Default for ErosionFilter {
    fn default() -> Self {
        Self {
            strength: 0.7,
            scale: 0.11,
            octaves: 6,
            gain: 0.62,
            lacunarity: 2.0,
            detail: 1.5,
            gully_weight: 0.6,
            ridge_rounding: 0.2,
            crease_rounding: 0.0,
            slope_onset: 0.25,
            flow_reach: 3.0,
            sediment: 0.55,
            assumed_slope: 1.5,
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
            octaves: self.octaves.clamp(1, MAX_OCTAVES),
            gain: f(self.gain, 0.1, 0.9),
            lacunarity: f(self.lacunarity, 1.2, 4.0),
            detail: f(self.detail, 0.2, 6.0),
            gully_weight: f(self.gully_weight, 0.0, 1.0),
            ridge_rounding: f(self.ridge_rounding, 0.0, 1.0),
            crease_rounding: f(self.crease_rounding, 0.0, 1.0),
            slope_onset: f(self.slope_onset, 0.05, 8.0),
            flow_reach: f(self.flow_reach, 0.1, 8.0),
            sediment: f(self.sediment, 0.0, 1.0),
            assumed_slope: f(self.assumed_slope, 0.05, 4.0),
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
pub fn sample(
    uv: [f32; 2],
    height: f32,
    grad: [f32; 2],
    p: &ErosionFilter,
    seed: u32,
) -> FilterSample {
    // The fade target: −1 in the valleys, +1 on the peaks. Wherever the mask
    // has closed, an octave fades to this instead of carving — which is what
    // keeps peaks pointed and stops valley floors from bulging.
    let altitude = (height * 2.0 - 1.0).clamp(-1.0, 1.0);

    let mut strength = p.strength * p.scale;
    let mut freq = 1.0 / (p.scale * CELL_PITCH);
    let mut fade = altitude;
    let mut carved = 0.0;
    let mut rounding_scale = 1.0;

    let slope = (grad[0] * grad[0] + grad[1] * grad[1]).sqrt().max(EPS);

    // Mask: 1 = this octave carves, 0 = it fades to the target instead.
    let input_rounding = rounding_at(p, altitude) * INPUT_ROUNDING * p.slope_onset;
    let mut mask = ease_out(round_toe(slope * p.slope_onset, input_rounding));

    // The ridge map runs the same recursion without the rounding or the gully
    // weighting, so it stays a crisp picture of where the water goes. Unlike
    // the height's fade target it starts at zero rather than at the altitude:
    // seeded from altitude, a wide flat basin reads as one enormous crease and
    // the sediment layer floods the whole thing. Starting at zero means ground
    // the recursion never opened on stays neutral, and only actual gully
    // structure registers.
    let mut ridge_mask = ease_out(slope * p.slope_onset * RIDGE_INPUT_ONSET);
    let mut ridge = 0.0;

    // Only the input slope's *direction* is trusted; its magnitude is replaced
    // by an assumed one. Measuring that assumption against the gullies' own
    // steepness — which works out to exactly `strength * τ`, the same at every
    // octave — makes branching independent of `strength` and `scale`, so
    // turning erosion up carves deeper without also stirring it into a mess.
    let gully_steepness = p.strength * std::f32::consts::TAU;
    let assumed = p.assumed_slope * gully_steepness;
    let mut flow = [grad[0] / slope * assumed, grad[1] / slope * assumed];

    for octave in 0..p.octaves {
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
        let octave_rounding = rounding_at(p, w.cosine) * rounding_scale * OCTAVE_ONSET;
        let opens = ease_out(round_toe(steepness * OCTAVE_ONSET, octave_rounding));
        mask = pow_inv(mask, p.detail) * opens;

        ridge = lerp(ridge, w.cosine, ridge_mask);
        ridge_mask *= ease_out(steepness * RIDGE_OCTAVE_ONSET);

        strength *= p.gain;
        freq *= p.lacunarity;
        // Rounding is specified in world size, so it grows with the frequency:
        // one setting rounds every octave by the same physical amount.
        rounding_scale *= p.lacunarity;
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

/// Rounding to use where the surface reads as `signal` (+1 ridge, −1 crease).
fn rounding_at(p: &ErosionFilter, signal: f32) -> f32 {
    lerp(p.crease_rounding, p.ridge_rounding, clamp01(signal + 0.5))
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
    ((params.scale * params.flow_reach * 0.5 * size as f32).round() as u32)
        .clamp(1, (size / 4).max(1))
}

/// Octaves worth running at this resolution: the rest would land below
/// Nyquist and add scratch, not gullies. Callers pass the result to
/// [`sample`], so a 256² preview and a 1024² export agree on everything they
/// can both resolve.
pub fn effective_octaves(size: u32, params: &ErosionFilter) -> u32 {
    let mut texels = params.scale * size as f32;
    let mut n = 0;
    while n < params.octaves && texels >= MIN_TEXELS_PER_GULLY {
        texels /= params.lacunarity;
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
pub fn apply(data: &mut [f32], size: u32, params: &ErosionFilter, seed: u32) {
    let mut p = params.sanitized();
    p.octaves = effective_octaves(size, &p);
    let src = normalized(data);
    let r = stencil_radius(size, &p);
    let inv = 1.0 / size as f32;
    for y in 0..size {
        for x in 0..size {
            let i = (y * size + x) as usize;
            let grad = gradient_at(&src, size, x, y, r);
            let s = sample([x as f32 * inv, y as f32 * inv], src[i], grad, &p, seed);
            data[i] = src[i] + s.height;
        }
    }
}

/// Ridge map for the whole grid: −1 in creases, +1 on ridges. Kept separate so
/// the height path pays nothing when nothing wants sediment.
pub fn ridge_map(data: &[f32], size: u32, params: &ErosionFilter, seed: u32) -> Vec<f32> {
    let mut p = params.sanitized();
    p.octaves = effective_octaves(size, &p);
    let src = normalized(data);
    let r = stencil_radius(size, &p);
    let inv = 1.0 / size as f32;
    let mut out = vec![0.0; (size * size) as usize];
    for y in 0..size {
        for x in 0..size {
            let i = (y * size + x) as usize;
            let grad = gradient_at(&src, size, x, y, r);
            out[i] = sample([x as f32 * inv, y as f32 * inv], src[i], grad, &p, seed).ridge;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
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
        apply(&mut a, 96, &ErosionFilter::default(), 7);
        apply(&mut b, 96, &ErosionFilter::default(), 7);
        assert_eq!(a, b);
    }

    #[test]
    fn seed_changes_the_gullies() {
        let (mut a, mut b) = (base(96), base(96));
        apply(&mut a, 96, &ErosionFilter::default(), 1);
        apply(&mut b, 96, &ErosionFilter::default(), 2);
        assert_ne!(a, b);
    }

    #[test]
    fn zero_strength_is_a_no_op() {
        let before = base(64);
        let mut after = before.clone();
        apply(
            &mut after,
            64,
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
        apply(&mut d, 128, &ErosionFilter::default(), 3);
        assert!(d.iter().all(|h| h.is_finite()));
        // The offset is bounded by `strength * scale * Σgainⁱ` either way,
        // around an input that lives in [0,1].
        assert!(d.iter().all(|h| (-0.3..=1.3).contains(h)), "range blew up");
    }

    #[test]
    fn erosion_adds_fine_relief() {
        let before = base(256);
        let mut after = before.clone();
        apply(&mut after, 256, &ErosionFilter::default(), 5);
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
        apply(&mut after, 128, &p, 11);
        let mut budget = 0.0;
        let mut s = p.strength * p.scale;
        for _ in 0..effective_octaves(128, &p) {
            budget += s;
            s *= p.gain;
        }
        let worst = before
            .iter()
            .zip(after.iter())
            .fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
        assert!(worst <= budget * 1.001, "moved {worst}, budget {budget}");
        assert!(worst > budget * 0.3, "barely moved: {worst} of {budget}");
    }

    #[test]
    fn octaves_drop_out_when_they_stop_resolving() {
        let p = ErosionFilter::default();
        // Never more than asked for, never fewer than one, and monotonic in
        // resolution — doubling the map can only ever add detail.
        let counts: Vec<u32> = [16u32, 64, 256, 512, 1024, 4096]
            .iter()
            .map(|s| effective_octaves(*s, &p))
            .collect();
        assert!(
            counts.iter().all(|n| (1..=p.octaves).contains(n)),
            "{counts:?}"
        );
        assert!(counts.windows(2).all(|w| w[1] >= w[0]), "{counts:?}");
        assert!(
            counts[0] < counts[counts.len() - 1],
            "resolution never mattered"
        );
        assert_eq!(effective_octaves(4096, &p), p.octaves);
    }

    #[test]
    fn ridge_map_is_signed_and_covers_both_ends() {
        let d = base(128);
        let rm = ridge_map(&d, 128, &ErosionFilter::default(), 2);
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
            octaves: 999,
            gain: -5.0,
            lacunarity: 0.0,
            detail: 0.0,
            gully_weight: 12.0,
            ridge_rounding: -1.0,
            crease_rounding: 9.0,
            slope_onset: 0.0,
            flow_reach: 0.0,
            sediment: -3.0,
            assumed_slope: 0.0,
        }
        .sanitized();
        assert!(p.octaves <= MAX_OCTAVES && p.scale > 0.0 && p.strength.is_finite());
        let mut d = base(64);
        apply(&mut d, 64, &p, 0);
        assert!(d.iter().all(|h| h.is_finite()));
    }
}
