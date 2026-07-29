//! Large-scale structure — the thing fractal noise does not have.
//!
//! Every generator in the stack is a *basis*: fBm, ridged, billow, midpoint.
//! Swapping between them changes the texture of the relief and nothing else,
//! because they are all statistically the same everywhere on the map. That is
//! what "self-similar" means, and it is why terrain built from noise alone
//! reads as one endless kind of place no matter which knob is turned. A real
//! landscape is not statistically the same everywhere: an island has a middle
//! and an edge, a rift valley has a *line* running through it, a volcano has a
//! centre. Those are structures, and they have to be *imposed* — no amount of
//! octave tuning will produce one by accident.
//!
//! So this is a second, non-fractal layer over the generator: a shape that
//! knows where the middle of the map is, plus a domain warp that stops the
//! shape from looking drawn with a compass. Two ingredients, and between them
//! the presets stop being eight ways of saying "mountains".
//!
//! **Domain warp is the cheaper half and does more.** Displacing the sample
//! position by a low-frequency noise before evaluating the fractal bends every
//! feature at once: ridges stop running in statistically straight lines,
//! valleys meander, coastlines acquire bays. It is one extra pair of noise
//! lookups and it is the difference between "procedural" and "somewhere".
//!
//! CPU reference here; `burysu-gpu/src/noise.wgsl` mirrors it op-for-op and
//! the two are compared in `burysu-gpu/tests/gpu_noise.rs`.

use serde::{Deserialize, Serialize};

/// The structure imposed on the generator's output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LandShape {
    /// No structure: the fractal, everywhere, as before.
    #[default]
    Plain,
    /// Land in the middle falling to nothing at the edge. The one shape that
    /// makes a map an *object* rather than a window onto an endless surface,
    /// which is why a slab of mountains cut off at the boundary never reads as
    /// an island however much water is poured around it.
    Island,
    /// A single wandering land/sea boundary: half the map is below the line.
    /// Where beaches come from.
    Coast,
    /// A linear trough — a graben, a rift, a glacial trench. The structure is a
    /// *line*, which is the one thing isotropic noise can never produce.
    Rift,
    /// A broad circular uplift. One centre, everything sloping off it.
    Dome,
    /// Raised rim, sunk floor: a caldera or an impact crater.
    Crater,
}

impl LandShape {
    pub const ALL: [LandShape; 6] = [
        LandShape::Plain,
        LandShape::Island,
        LandShape::Coast,
        LandShape::Rift,
        LandShape::Dome,
        LandShape::Crater,
    ];

    pub fn word(self) -> &'static str {
        match self {
            LandShape::Plain => "plain",
            LandShape::Island => "island",
            LandShape::Coast => "coast",
            LandShape::Rift => "rift",
            LandShape::Dome => "dome",
            LandShape::Crater => "crater",
        }
    }

    /// The index the WGSL kernel switches on. Stable — the shader has the same
    /// numbers written into it.
    pub fn index(self) -> u32 {
        match self {
            LandShape::Plain => 0,
            LandShape::Island => 1,
            LandShape::Coast => 2,
            LandShape::Rift => 3,
            LandShape::Dome => 4,
            LandShape::Crater => 5,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Landform {
    pub shape: LandShape,
    /// How much the structure imposes itself over the fractal, 0..1.
    pub amount: f32,
    /// Size of the feature, as a fraction of the half-map. 1.0 puts an
    /// island's shore exactly on the map edge, which is the one value that
    /// does not work — leave room for the sea.
    pub radius: f32,
    /// Domain warp, 0..1. Bends everything the generator draws.
    pub warp: f32,
}

impl Default for Landform {
    fn default() -> Self {
        Self {
            shape: LandShape::Plain,
            amount: 0.8,
            radius: 0.7,
            warp: 0.25,
        }
    }
}

impl Landform {
    pub fn sanitized(&self) -> Self {
        let f = |v: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { lo };
        Self {
            shape: self.shape,
            amount: f(self.amount, 0.0, 1.0),
            radius: f(self.radius, 0.1, 1.4),
            warp: f(self.warp, 0.0, 1.0),
        }
    }

    /// Nothing to impose — the generator can skip all of this.
    pub fn is_plain(&self) -> bool {
        self.shape == LandShape::Plain && self.warp <= 0.0
    }
}

/// Frequency of the warp field, in map widths. Low: the warp has to move
/// *features*, and a warp as fine as the detail it displaces is just more
/// noise added to noise.
const WARP_FREQ: f32 = 2.3;
/// How far a warp of 1.0 displaces the sample, in map widths. Beyond about a
/// fifth of the map the fractal starts folding over itself and the terrain
/// grows visible creases where the field turns back on itself.
const WARP_REACH: f32 = 0.18;
/// Rough amplitude of the generator's own output, so a structure of `amount`
/// 1.0 is comparable to the relief it is shaping rather than swamping it.
const RELIEF: f32 = 1.6;
/// How much a shore is *not* a cliff: the fraction of the radius over which an
/// island or coast falls away.
const SHORE: f32 = 0.42;
/// Half-width of the region a border falloff leaves entirely alone, in centred
/// map units. Outside it the land is taken away — sooner at the corners than
/// at the edge midpoints, because a corner is further from the middle than an
/// edge is.
const KEEP: f32 = 0.46;
/// How far past `KEEP` the border takes the land away.
const BORDER: f32 = 0.46;
/// How far the border field leans from a rounded box toward a circle.
///
/// A box distance is the right *idea* — it keeps land off all four edges
/// evenly — but its isolines have straight sides, and a straight side is
/// exactly what makes an island read as square however much noise is thrown at
/// the coast. A circle has no straight sides but pulls the whole shape toward
/// a disc, which is the other failure.
///
/// So: blend. The two distances **agree exactly on the axes**, so the edge
/// midpoints are untouched and the map is used to the same depth; they differ
/// most on the diagonals, where the circle is much further out. Blending
/// therefore does one thing only — it takes more land away toward the corners
/// — and it rounds the isolines while doing it. Two complaints, one term.
const CORNER: f32 = 0.55;
/// How far the seabed keeps going down past the shore.
///
/// Masking the land to zero is not enough: zero becomes the map's minimum, the
/// whole area outside the island sits at exactly one depth, and it renders as
/// a flat shelf with the map's own rectangle visible in the water. So the bed
/// keeps descending after the land has run out — but *gradually*, driven by
/// how far below sea level the land field is rather than by a constant, or the
/// step just moves outward and the shelf comes back.
///
/// Modest, too. A deep bed becomes the bulk of the height range, normalisation
/// squeezes the land into the top of it, and every material window ends up
/// somewhere it was not calibrated for — the symptom is snow at sea level.
const SEABED: f32 = 0.34;

/// Displace a sample position before the fractal sees it.
///
/// The two lookups use decorrelated seeds and offsets; using the same field
/// for both axes would shear the terrain along one diagonal instead of bending
/// it, which is a distinctive and quite wrong-looking artifact.
pub fn warp(
    x: f32,
    y: f32,
    seed: u32,
    strength: f32,
    noise: impl Fn(f32, f32, u32) -> f32,
) -> (f32, f32) {
    if strength <= 0.0 {
        return (x, y);
    }
    let wx = noise(
        x * WARP_FREQ + 11.3,
        y * WARP_FREQ + 5.1,
        seed ^ 0x9e37_79b9,
    );
    let wy = noise(
        x * WARP_FREQ + 3.7,
        y * WARP_FREQ + 19.3,
        seed ^ 0x85eb_ca6b,
    );
    let reach = strength * WARP_REACH;
    (x + (wx - 0.5) * reach, y + (wy - 0.5) * reach)
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How far past the keep-out region a centred point lies — 0 inside it, rising
/// outward. See [`CORNER`] for why it is two distances and not one.
///
/// Worth reading the numbers: on the axis at 0.8 both terms give 0.34, so the
/// blend changes nothing there. On the diagonal at (0.6, 0.6) the box gives
/// 0.20 and the circle 0.39, so the blend gives 0.30 — half again as much
/// water taken out of the corner, with the straight side gone.
fn edge_distance(px: f32, py: f32) -> f32 {
    let qx = (px.abs() - KEEP).max(0.0);
    let qy = (py.abs() - KEEP).max(0.0);
    let boxed = (qx * qx + qy * qy).sqrt();
    let round = ((px * px + py * py).sqrt() - KEEP).max(0.0);
    boxed * (1.0 - CORNER) + round * CORNER
}
/// How much of the land's texture survives out at sea. Not zero: a seabed is
/// not a sheet of glass, and the shallows are the part of it anyone sees.
const SEA_DETAIL: f32 = 0.25;

/// Sink the ground toward the sea **without flattening it**.
///
/// A landmass mask is the obvious thing to multiply the height by, and
/// multiplying is the one thing not to do. `h · mask` is a gain control on the
/// whole octave stack: at mask 0.5 every octave is halved, and the finest ones
/// — which had the least amplitude to begin with — are the first to disappear.
/// The coast comes out smooth in a way no coast is, and the generator's own
/// controls stop visibly doing anything, because most of what they change is
/// the detail that just got scaled away.
///
/// It matters more than it looks, because a mask spends most of its area
/// inside its own transition. Measured on the island shape: only a third of
/// the landmass reaches mask 1. The other two thirds were being smoothed by a
/// factor of two or more, and the land's local relief came out five times
/// weaker than the same generator with no landform at all.
///
/// So the mask moves the ground **down** rather than scaling it, and the
/// relief rides along at nearly full strength until the water is deep. Two
/// curves, because they answer different questions: where the ground sits
/// follows the mask directly, and how rough it is follows its square root —
/// still 0.7 at the halfway point — plus a floor, so a seabed keeps some
/// texture instead of becoming a plane.
///
/// This is the standard relief-preserving form (`H = base + relief · mask`
/// with a detail floor `mask + (1 − mask)·ε`) rather than the multiplicative
/// one. Houdini's heightfield masking and Unity's terrain mask filters both
/// document the same distinction — shifting a baseline versus scaling an
/// amplitude — and it is the reason the first is the default there.
fn sink(h: f32, mask: f32, drop: f32) -> f32 {
    let relief = SEA_DETAIL + (1.0 - SEA_DETAIL) * mask.max(0.0).sqrt();
    h * relief - (1.0 - mask) * drop
}

/// Impose the structure on one sample.
///
/// `x`, `y` are the *unwarped* position in [0,1]² — the structure is placed on
/// the map, not on the warped copy of it, or an island's shore would wander
/// off the edge. `wobble` is a noise value in [0,1] used to make boundaries
/// meander; passing a constant gives compass-drawn shapes.
pub fn shape(h: f32, x: f32, y: f32, wobble: f32, continent: f32, p: &Landform) -> f32 {
    if p.shape == LandShape::Plain || p.amount <= 0.0 {
        return h;
    }
    // Centred coordinates: the map is [-1, 1] on both axes.
    let (px, py) = (x * 2.0 - 1.0, y * 2.0 - 1.0);
    let wob = (wobble - 0.5) * 2.0;

    match p.shape {
        LandShape::Plain => h,

        // Two masks, and neither of them is a circle.
        //
        // A radial falloff makes a *disc*, and no amount of wobble on the
        // radius hides it — the eye reads the round outline first and
        // everything else second. The mistake is asking one function to do two
        // jobs. Keeping land off the edge of the map is a constraint about the
        // *map* (`edge_distance`): corners are further out than edge midpoints,
        // so they go to sea first, and the result is a shape with no obvious
        // centre. Deciding where the coast runs is a question about the *land*,
        // and it wants noise — so the coastline comes from thresholding a
        // low-frequency field, which gives bays, headlands, peninsulas and the
        // occasional offshore islet for free, none of which a radius can
        // produce.
        LandShape::Island => {
            let border = 1.0 - smoothstep(0.0, BORDER, edge_distance(px, py));
            // One smooth field for the whole question — land where it is above
            // sea level, seabed where it is below, and the depth follows how
            // far below. Deriving both from the *same* signed quantity is what
            // keeps the coast and the bed continuous with each other.
            // The threshold has to sit near the field's *mean* or it does not
            // bite: value noise concentrates around 0.5, so a threshold well
            // below that leaves the whole map above sea level and the border
            // falloff becomes the coastline — which is a rounded box, which is
            // to say a disc, which is the thing this shape exists to avoid.
            let t = 0.66 - p.radius * 0.22;
            let d = continent * border - t;
            let mask = smoothstep(0.0, 0.07, d);
            let bed = (1.0 - smoothstep(-0.34, 0.0, d)) * SEABED * RELIEF;
            // `KEEP * RELIEF` is the height the land gives up on its way to the
            // waterline — what `h * (1 - mask)` used to take out of it, taken
            // as a descent now rather than as a scaling.
            let shaped = sink(h, mask, KEEP * RELIEF) - bed;
            h * (1.0 - p.amount) + shaped * p.amount
        }

        // A single boundary running across the map, rather than around a
        // centre. Angled off the axes so it does not line up with the
        // heightmap's own rows.
        LandShape::Coast => {
            // The continent field rather than the fine wobble: a coastline's
            // bays are kilometres across, not metres.
            let d = px * 0.83 + py * 0.56 + (continent - 0.5) * 1.5 + wob * 0.15
                - (p.radius - 0.7) * 2.0;
            let mask = smoothstep(-SHORE, SHORE, d);
            let bed = (1.0 - smoothstep(-SHORE * 2.4, -SHORE * 0.2, d)) * SEABED * RELIEF;
            let shaped = sink(h, mask, KEEP * RELIEF) - bed;
            h * (1.0 - p.amount) + shaped * p.amount
        }

        // Subtractive, and the only shape whose structure is a line. Distance
        // to a wandering line through the middle; the trough is deepest on it.
        LandShape::Rift => {
            let d = (px * -0.56 + py * 0.83 + wob * 0.35).abs();
            let trough = 1.0 - smoothstep(0.0, p.radius, d);
            h - trough * p.amount * RELIEF * 0.55
        }

        // Additive: everything slopes off one centre.
        LandShape::Dome => {
            let r = ((px * px + py * py).sqrt() + wob * 0.12) / p.radius;
            let rise = 1.0 - smoothstep(0.0, 1.0, r);
            h + rise * rise * p.amount * RELIEF * 0.9
        }

        // Rim and floor. The rim is a ring, so it is a bump in *r* rather than
        // in position — the one structure that is neither a peak nor a basin.
        LandShape::Crater => {
            let r = ((px * px + py * py).sqrt() + wob * 0.10) / p.radius;
            let rim = (-((r - 1.0) * (r - 1.0)) * 9.0).exp();
            let floor = 1.0 - smoothstep(0.72, 1.0, r);
            h + (rim * 1.15 - floor * 0.95) * p.amount * RELIEF * 0.7
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::{generate_raw, NoiseParams};

    fn params(shape: LandShape) -> NoiseParams {
        NoiseParams {
            octaves: 5,
            landform: Landform {
                shape,
                ..Landform::default()
            },
            ..NoiseParams::default()
        }
    }

    /// 256², the default map size — not a smaller one for speed. Below about
    /// 128² the generator's octave ceiling (`terrain::effective_octaves`) cuts
    /// the fractal to four octaves, and the finest of those spans six texels;
    /// a coastline built from that alone is smooth enough to read as a disc.
    /// The property these tests assert is real, but it needs a map with room
    /// to express it.
    fn map(shape: LandShape) -> (u32, Vec<f32>) {
        let n = 256;
        (n, generate_raw(n, &params(shape)))
    }

    fn at(data: &[f32], n: u32, x: u32, y: u32) -> f32 {
        data[(y * n + x) as usize]
    }

    /// The one the user will notice first: an island has to reach the sea
    /// before it reaches the edge of the map. A slab of mountains cut off at
    /// the boundary is not an island however much water is poured around it.
    #[test]
    fn an_island_is_lower_at_the_edge_than_in_the_middle() {
        let (n, data) = map(LandShape::Island);
        let middle: f32 = {
            let (a, b) = (n * 3 / 8, n * 5 / 8);
            let mut s = 0.0;
            for y in a..b {
                for x in a..b {
                    s += at(&data, n, x, y);
                }
            }
            s / ((b - a) * (b - a)) as f32
        };
        let border: f32 = {
            let mut s = 0.0;
            for i in 0..n {
                s += at(&data, n, i, 0) + at(&data, n, i, n - 1);
                s += at(&data, n, 0, i) + at(&data, n, n - 1, i);
            }
            s / (4 * n) as f32
        };
        assert!(
            border < middle * 0.25,
            "island border averages {border:.3} against a middle of {middle:.3}"
        );
    }

    /// The land keeps its texture whatever is around it.
    ///
    /// A landmass mask multiplied into the height is a gain control on the
    /// whole octave stack, and a mask spends most of its area inside its own
    /// transition — only a third of the island's land reaches mask 1. So the
    /// other two thirds were smoothed by a factor of two or more, the coast
    /// came out smooth in a way no coast is, and the generator's own controls
    /// stopped visibly doing anything, because most of what they change is the
    /// detail that had just been scaled away.
    ///
    /// Measured as mean departure from a 5×5 neighbourhood, on land only,
    /// against the same generator with no landform at all. It was five times
    /// weaker before `sink`; what remains is the honest part — a map with a
    /// seabed in it spends some of its range on the seabed.
    #[test]
    fn a_landform_shapes_the_land_without_smoothing_it() {
        let n = 256usize;
        let relief_on_land = |shape: LandShape, amount: f32| {
            let raw = crate::generate_raw(
                n as u32,
                &crate::NoiseParams {
                    landform: Landform {
                        shape,
                        amount,
                        radius: 0.74,
                        warp: 0.25,
                    },
                    ..Default::default()
                },
            );
            let (lo, hi) = raw
                .iter()
                .fold((f32::MAX, f32::MIN), |(l, h), x| (l.min(*x), h.max(*x)));
            let span = (hi - lo).max(f32::EPSILON);
            let at = |i: usize| (raw[i] - lo) / span;
            let (mut acc, mut count) = (0.0f32, 0.0f32);
            for y in 2..n - 2 {
                for x in 2..n - 2 {
                    let i = y * n + x;
                    if at(i) <= 0.35 {
                        continue; // sea
                    }
                    let mut mean = 0.0;
                    for dy in 0..5 {
                        for dx in 0..5 {
                            mean += at((y + dy - 2) * n + x + dx - 2);
                        }
                    }
                    acc += (at(i) - mean / 25.0).abs();
                    count += 1.0;
                }
            }
            acc / count.max(1.0)
        };

        let plain = relief_on_land(LandShape::Plain, 0.0);
        for (shape, amount) in [(LandShape::Island, 1.0), (LandShape::Coast, 0.9)] {
            let shaped = relief_on_land(shape, amount);
            assert!(
                shaped > plain / 3.0,
                "{shape:?} at {amount} leaves the land {:.1} times smoother than no \
                 landform ({shaped:.5} against {plain:.5}) — the mask is scaling the \
                 relief rather than lowering the ground",
                plain / shaped
            );
        }
    }

    /// The complaint this shape exists to answer: an island must not read as a
    /// disc. Measured as the distance from the middle to the coastline along
    /// rays in every direction — a circle gives the same number every time,
    /// and a coastline does not.
    #[test]
    fn an_island_is_not_a_circle() {
        let (n, data) = map(LandShape::Island);
        // Sea level: the water a scene would sit at, as a share of the range.
        let mut sorted = data.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let sea = sorted[sorted.len() * 45 / 100];

        let mut reach = Vec::new();
        for k in 0..24 {
            let a = std::f32::consts::TAU * k as f32 / 24.0;
            let (dx, dy) = (a.cos(), a.sin());
            let mut last = 0.0f32;
            for step in 0..100 {
                let t = step as f32 / 100.0;
                let (u, v) = (0.5 + dx * t * 0.5, 0.5 + dy * t * 0.5);
                let (x, y) = (
                    ((u * (n - 1) as f32) as u32).min(n - 1),
                    ((v * (n - 1) as f32) as u32).min(n - 1),
                );
                if at(&data, n, x, y) > sea {
                    last = t;
                }
            }
            reach.push(last);
        }
        let mean = reach.iter().sum::<f32>() / reach.len() as f32;
        assert!(mean > 0.1, "no island at all (mean reach {mean:.3})");
        let spread = reach
            .iter()
            .map(|r| (r - mean).abs())
            .fold(0.0f32, f32::max)
            / mean;
        assert!(
            spread > 0.35,
            "the coastline sits at {:.0}% of one radius in every direction — \
             that is a disc, not an island",
            (1.0 - spread) * 100.0
        );
    }

    /// The border has to bite harder toward the corners than along the axes,
    /// and it has to do it *smoothly* — the failure this replaced was a box
    /// distance whose isolines have four straight sides, which reads as a
    /// square island no matter what the coastline noise does on top of it.
    #[test]
    fn the_border_takes_the_corners_first() {
        // On the axes the blend must be a no-op, or the island shrinks off all
        // four sides at once and the map is wasted.
        for a in [0.5f32, 0.7, 0.9, 1.0] {
            let boxed = (a - KEEP).max(0.0);
            assert!((edge_distance(a, 0.0) - boxed).abs() < 1e-5);
            assert!((edge_distance(0.0, a) - boxed).abs() < 1e-5);
        }

        // The shape of the field, measured the way the eye reads it: how far
        // out the half-blocked contour sits, as a function of direction. A box
        // reaches much further along its diagonals than across its faces —
        // that *is* the square — and a circle reaches equally far in every
        // direction. The blend has to land nearer the circle without becoming
        // one, which the coastline noise then breaks up.
        let contour = |f: &dyn Fn(f32, f32) -> f32| {
            let mut out = Vec::new();
            for k in 0..24 {
                let a = std::f32::consts::FRAC_PI_2 * k as f32 / 23.0;
                let (c, s) = (a.cos(), a.sin());
                let mut r = 0.0;
                for step in 0..2000 {
                    let t = step as f32 / 1000.0;
                    if f(t * c, t * s) < BORDER * 0.5 {
                        r = t;
                    }
                }
                out.push(r);
            }
            let lo = out.iter().copied().fold(f32::MAX, f32::min);
            let hi = out.iter().copied().fold(0.0f32, f32::max);
            hi / lo
        };
        let boxed = contour(&|x: f32, y: f32| {
            let qx = (x.abs() - KEEP).max(0.0);
            let qy = (y.abs() - KEEP).max(0.0);
            (qx * qx + qy * qy).sqrt()
        });
        let blended = contour(&|x, y| edge_distance(x, y));
        assert!(
            boxed > 1.2,
            "the box was not square to begin with ({boxed:.3}) — this test proves nothing"
        );
        assert!(
            blended < 1.0 + (boxed - 1.0) * 0.65,
            "the border still reaches {blended:.3}× further into the corners than \
             across the faces, against the box's {boxed:.3}"
        );
        assert!(
            blended > 1.02,
            "the border is a circle ({blended:.3}) — the map's corners are wasted"
        );
    }

    /// Every shape must actually change the terrain, and change it
    /// *differently* — six names for one landscape would be the same mistake
    /// the noise-kind menu made.
    #[test]
    fn every_shape_makes_a_different_landscape() {
        let mut seen: Vec<(LandShape, Vec<f32>)> = Vec::new();
        for shape in LandShape::ALL {
            let (_, data) = map(shape);
            for (other, prev) in &seen {
                let diff = data
                    .iter()
                    .zip(prev)
                    .map(|(a, b)| (a - b).abs())
                    .fold(0.0f32, f32::max);
                assert!(
                    diff > 0.05,
                    "{shape:?} and {other:?} differ by at most {diff:.4}"
                );
            }
            seen.push((shape, data));
        }
    }

    /// A rift is a *line*. Sampling across it must find the trough at roughly
    /// the same offset every time, which is exactly what isotropic noise
    /// cannot do.
    #[test]
    fn a_rift_runs_in_a_line() {
        let (n, data) = map(LandShape::Rift);
        // For several rows, find where the row is lowest, in the coordinate
        // measured along the rift's own normal.
        let mut offsets = Vec::new();
        for row in (n / 6..n * 5 / 6).step_by((n / 12) as usize) {
            let mut best = (f32::MAX, 0u32);
            for x in 0..n {
                let h = at(&data, n, x, row);
                if h < best.0 {
                    best = (h, x);
                }
            }
            let (px, py) = (
                best.1 as f32 / (n - 1) as f32 * 2.0 - 1.0,
                row as f32 / (n - 1) as f32 * 2.0 - 1.0,
            );
            offsets.push(px * -0.56 + py * 0.83);
        }
        let mean = offsets.iter().sum::<f32>() / offsets.len() as f32;
        let spread = offsets
            .iter()
            .map(|o| (o - mean).abs())
            .fold(0.0f32, f32::max);
        assert!(
            spread < 0.55,
            "the low ground wanders {spread:.2} across the rift's normal — that is not a line"
        );
    }

    /// Warping has to bend the terrain, not merely re-roll it: the same seed
    /// with and without warp should be recognisably related but not equal.
    #[test]
    fn warp_changes_the_terrain_without_replacing_it() {
        let n = 96;
        let straight = NoiseParams {
            octaves: 5,
            landform: Landform {
                shape: LandShape::Plain,
                warp: 0.0,
                ..Landform::default()
            },
            ..NoiseParams::default()
        };
        let bent = NoiseParams {
            landform: Landform {
                warp: 0.7,
                ..straight.landform
            },
            ..straight
        };
        let a = generate_raw(n, &straight);
        let b = generate_raw(n, &bent);
        let delta = a.iter().zip(&b).map(|(x, y)| (x - y).abs()).sum::<f32>() / a.len() as f32;
        assert!(delta > 0.02, "warp barely moved anything ({delta:.4})");
        // …and the overall relief is preserved: a warp displaces, it does not
        // add or remove height.
        let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
        assert!(
            (mean(&a) - mean(&b)).abs() < 0.12 * mean(&a).abs().max(0.05),
            "warp changed the mean height"
        );
    }

    #[test]
    fn sanitize_tames_hostile_params() {
        let bad = Landform {
            shape: LandShape::Crater,
            amount: f32::NAN,
            radius: -3.0,
            warp: f32::INFINITY,
        }
        .sanitized();
        assert!(bad.amount.is_finite() && bad.radius >= 0.1 && bad.warp.is_finite());
    }
}
