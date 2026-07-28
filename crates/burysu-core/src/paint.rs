//! Painted masks: the part of the landscape the user points at rather than
//! describes.
//!
//! Everything else in this crate is a *rule* — a generator, a bedding
//! operator, three altitude bands. Rules are what make a landscape look like
//! a landscape, and they are also what make it impossible to say "not here".
//! This module is the exception, and it is deliberately the only one.
//!
//! **Strokes, not a bitmap.** The document stores the path the pointer took
//! and the brush it was holding, never the pixels that came out. That is the
//! same choice the rest of the document makes — a terrain is params and a seed,
//! not a heightmap — and it buys the same four things: a scene file stays
//! kilobytes, a stroke is one undoable command, the `.muse` transcript can
//! print it as text and read it back, and the mask is *resolution
//! independent*, so the 256² you tune at and the 2048² you render at get the
//! same painting rather than the same number of texels.
//!
//! **A stroke is a distance field, not a row of stamps.** The usual way to
//! draw one is to stamp a dab every so often along the path and composite the
//! dabs together. We don't, because with a radial falloff that never rises and
//! `max` compositing, the union of those dabs *is* the falloff applied to the
//! path's own distance field — the dabs were only ever a way of approximating
//! it. Evaluating the distance directly removes the spacing constant, removes
//! the dab loop, and removes the last way the result could depend on how fast
//! the pointer was sampled. A stroke drawn on a 60 Hz laptop and the same
//! stroke drawn on a 144 Hz tablet rasterize identically, which they must:
//! the document is replayed, and a replay that depended on frame rate would
//! not be a replay.
//!
//! Repeated strokes *do* build up on each other — that is what painting is —
//! but a single stroke lays down its brush once no matter how slowly it was
//! drawn.
//!
//! **What the masks are for.** Two of the five channels move the ground
//! itself; three of them say where an erosion band applies, overriding the
//! altitude window it would otherwise be confined to. See
//! [`crate::erosion::zone_weights_painted`] for how the override stays a
//! partition of unity, which the whole banding scheme depends on.

use serde::{Deserialize, Serialize};

use crate::erosion::ZONE_NAMES;

/// Resolution of every painted mask, independent of the terrain's own.
///
/// Fixed rather than tied to the heightmap because the two are answering
/// different questions. A heightmap wants every texel the device will carry;
/// a painted mask is a hand-drawn region, and a hand cannot draw a feature
/// four texels wide — it is being sampled with a brush whose *smallest*
/// setting spans ten. Decoupling them also means changing the terrain
/// resolution does not resample the painting, and that the mask costs the
/// same three megabytes whether the terrain is 256² or 2048².
pub const PAINT_RES: u32 = 512;

/// Texels in one channel.
pub const CHANNEL_LEN: usize = (PAINT_RES * PAINT_RES) as usize;

/// Ground, smooth, and one per erosion band.
pub const CHANNELS: usize = 5;

/// Ceiling on strokes per terrain. The document holds a list a user built by
/// hand, but it is also a file that can be edited or generated, and the
/// rasterizer runs on every rebuild — so it needs a bound that does not depend
/// on anyone's restraint. Same reasoning as `MAX_SIM_PASSES`.
pub const MAX_STROKES: usize = 512;

/// Ceiling on points in one stroke. At [`MIN_POINT_STEP`] this is a path some
/// forty times the width of the map, which no hand draws by accident.
pub const MAX_POINTS: usize = 1024;

/// How far the pointer must travel before the path gains another point, in map
/// units. Two mask texels: closer than that and the extra point cannot change
/// the rasterization, it can only make the document bigger and the rebuild
/// slower.
pub const MIN_POINT_STEP: f32 = 2.0 / PAINT_RES as f32;

/// Smallest and largest brush, as a fraction of the map's width. The floor is
/// five mask texels across, below which the brush stops being a brush and
/// starts being aliasing.
pub const MIN_RADIUS: f32 = 5.0 / PAINT_RES as f32;
pub const MAX_RADIUS: f32 = 0.5;

/// Which channel a stroke writes into.
///
/// The first two move the ground. The last three are the erosion bands, and
/// painting one of those does not carve anything — it says *this band's
/// settings apply here*, which is a different and much more useful thing than
/// a brush that deposits gullies: the band's own parameters still decide what
/// the gullies look like, so a painted region reads as part of the same
/// landscape rather than as something dropped on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub enum PaintTarget {
    /// Raise where the flow is positive, carve where it is negative.
    Ground,
    /// Soften. Signless — there is no such thing as un-smoothing, and a
    /// control whose other half does nothing is worse than half a control.
    Smooth,
    /// One erosion band's mask, indexed as [`crate::erosion::LOWLAND`] and
    /// friends. Positive claims the ground for this band; negative gives it up,
    /// and giving up all three is how you say "no erosion here at all".
    Zone(u8),
}

impl PaintTarget {
    /// Every target, in the order the panel lists them.
    pub const ALL: [PaintTarget; CHANNELS] = [
        PaintTarget::Ground,
        PaintTarget::Smooth,
        PaintTarget::Zone(0),
        PaintTarget::Zone(1),
        PaintTarget::Zone(2),
    ];

    /// The one word that names this target everywhere — the panel, the
    /// assistant's vocabulary, the transcript, and the document.
    pub fn word(&self) -> &'static str {
        match self {
            PaintTarget::Ground => "ground",
            PaintTarget::Smooth => "smooth",
            PaintTarget::Zone(b) => ZONE_NAMES[(*b as usize).min(ZONE_NAMES.len() - 1)],
        }
    }

    pub fn from_word(word: &str) -> Option<PaintTarget> {
        match word {
            "ground" => Some(PaintTarget::Ground),
            "smooth" => Some(PaintTarget::Smooth),
            other => ZONE_NAMES
                .iter()
                .position(|n| *n == other)
                .map(|b| PaintTarget::Zone(b as u8)),
        }
    }

    /// Index into a [`Masks`] channel.
    pub fn channel(&self) -> usize {
        match self {
            PaintTarget::Ground => 0,
            PaintTarget::Smooth => 1,
            PaintTarget::Zone(b) => 2 + (*b as usize).min(ZONE_NAMES.len() - 1),
        }
    }

    /// Whether the sign of the flow means anything for this target.
    pub fn is_signed(&self) -> bool {
        !matches!(self, PaintTarget::Smooth)
    }

    fn sanitized(self) -> Self {
        match self {
            PaintTarget::Zone(b) if b as usize >= ZONE_NAMES.len() => PaintTarget::Zone(0),
            other => other,
        }
    }
}

impl From<PaintTarget> for String {
    fn from(t: PaintTarget) -> String {
        t.word().to_string()
    }
}

impl TryFrom<String> for PaintTarget {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        PaintTarget::from_word(&s).ok_or_else(|| format!("unknown paint target `{s}`"))
    }
}

/// The three numbers that describe a brush.
///
/// There is no fourth. Size, edge and amount are the whole of a radial brush;
/// everything else a paint program offers — texture, scatter, angle, jitter —
/// exists to imitate a physical tip, and a mask that says *where a rule
/// applies* has no tip to imitate.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Brush {
    /// Half-width, as a fraction of the map.
    pub radius: f32,
    /// Where the edge starts, as a fraction of the radius. 0 fades from the
    /// very centre; 1 is a disc with a cliff at the rim.
    pub hardness: f32,
    /// How much this stroke lays down, signed for the targets that have a
    /// sign. One stroke never exceeds this no matter how slowly it is drawn;
    /// crossing your own line twice needs two strokes.
    pub flow: f32,
}

impl Default for Brush {
    fn default() -> Self {
        Self {
            radius: 0.08,
            hardness: 0.4,
            flow: 0.7,
        }
    }
}

impl Brush {
    pub fn sanitized(&self, target: PaintTarget) -> Brush {
        let f = |v: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { lo };
        let flow = f(self.flow, -1.0, 1.0);
        Brush {
            radius: f(self.radius, MIN_RADIUS, MAX_RADIUS),
            hardness: f(self.hardness, 0.0, 1.0),
            flow: if target.is_signed() { flow } else { flow.abs() },
        }
    }

    /// Brush weight at a distance from the path, in map units.
    ///
    /// Ascending edges only — a descending `smoothstep` is undefined in
    /// several lowered intrinsics, and this function has a WGSL twin.
    pub fn falloff(&self, dist: f32) -> f32 {
        let t = (dist / self.radius.max(1e-6)).clamp(0.0, 1.0);
        1.0 - smoothstep(self.hardness, 1.0, t)
    }
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// One pass of the brush: where it went, and what it was set to when it went
/// there.
///
/// The brush settings are copied into the stroke rather than referenced,
/// because a stroke is a historical fact. Changing the radius slider must not
/// reach back and re-draw what you painted a minute ago, and a stroke that
/// pointed at the current settings would do exactly that.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stroke {
    pub target: PaintTarget,
    pub brush: Brush,
    /// The path, in map uv. One point is a legal stroke — that is a dab.
    pub points: Vec<[f32; 2]>,
}

impl Stroke {
    pub fn new(target: PaintTarget, brush: Brush, start: [f32; 2]) -> Self {
        Self {
            target,
            brush,
            points: vec![start],
        }
    }

    /// Whether `p` is far enough from the end of the path to be worth keeping.
    /// The capture side asks before appending, which is what bounds both the
    /// document size and the rebuild rate during a drag.
    pub fn wants_point(&self, p: [f32; 2]) -> bool {
        if self.points.len() >= MAX_POINTS {
            return false;
        }
        match self.points.last() {
            None => true,
            Some(last) => {
                let (dx, dy) = (p[0] - last[0], p[1] - last[1]);
                dx * dx + dy * dy >= MIN_POINT_STEP * MIN_POINT_STEP
            }
        }
    }

    pub fn sanitized(&self) -> Stroke {
        let target = self.target.sanitized();
        Stroke {
            target,
            brush: self.brush.sanitized(target),
            points: self
                .points
                .iter()
                .filter(|p| p[0].is_finite() && p[1].is_finite())
                .take(MAX_POINTS)
                .map(|p| [p[0].clamp(-1.0, 2.0), p[1].clamp(-1.0, 2.0)])
                .collect(),
        }
    }
}

/// A stroke list trimmed to what the rasterizer will actually run.
///
/// Points are allowed slightly off the map (the clamp above is [-1, 2], not
/// [0, 1]) so that a stroke drawn off the edge still leans onto it — cutting
/// the path at the border instead would put a straight brush-wide seam along
/// the map's edge, which is the artefact people paint off the edge to avoid.
pub fn sanitize_strokes(strokes: &[Stroke]) -> Vec<Stroke> {
    strokes
        .iter()
        .take(MAX_STROKES)
        .map(Stroke::sanitized)
        .filter(|s| !s.points.is_empty() && s.brush.flow != 0.0)
        .collect()
}

/// The rasterized painting: five channels at [`PAINT_RES`]², laid out
/// channel-major so any run of channels can be handed to the GPU as one
/// contiguous slice.
#[derive(Clone, Debug, PartialEq)]
pub struct Masks {
    data: Vec<f32>,
    live: [bool; CHANNELS],
}

impl Default for Masks {
    fn default() -> Self {
        Self::blank()
    }
}

impl Masks {
    /// Nothing painted. Costs no allocation, and every sample reads zero —
    /// which is exactly the identity for all five channels, so an unpainted
    /// document runs the same code as a painted one and gets the same answer
    /// it did before this module existed.
    pub fn blank() -> Self {
        Self {
            data: Vec::new(),
            live: [false; CHANNELS],
        }
    }

    pub fn is_blank(&self) -> bool {
        self.data.is_empty()
    }

    /// Whether any stroke touched this channel. The GPU skips uploading a dead
    /// channel and the kernels skip reading one.
    pub fn has(&self, channel: usize) -> bool {
        self.live.get(channel).copied().unwrap_or(false)
    }

    /// Whether any of the three band masks was painted.
    pub fn has_zones(&self) -> bool {
        (2..CHANNELS).any(|c| self.has(c))
    }

    /// A contiguous run of channels, for upload. Empty when nothing is
    /// painted.
    pub fn slice(&self, from: usize, to: usize) -> &[f32] {
        if self.data.is_empty() {
            &[]
        } else {
            &self.data[from * CHANNEL_LEN..to * CHANNEL_LEN]
        }
    }

    /// Bilinear sample, edges clamped. Mirrored in WGSL.
    pub fn sample(&self, channel: usize, uv: [f32; 2]) -> f32 {
        if !self.has(channel) {
            return 0.0;
        }
        let n = PAINT_RES as i32;
        let base = channel * CHANNEL_LEN;
        // Texel centres: the mask covers the map, so uv 0 is the centre of the
        // first texel and uv 1 the centre of the last. Sampling on the corners
        // instead would shift the whole painting half a texel and make a
        // stroke drawn on the edge lean off the map.
        let fx = uv[0] * (n - 1) as f32;
        let fy = uv[1] * (n - 1) as f32;
        let x0 = (fx.floor() as i32).clamp(0, n - 1);
        let y0 = (fy.floor() as i32).clamp(0, n - 1);
        let x1 = (x0 + 1).min(n - 1);
        let y1 = (y0 + 1).min(n - 1);
        let tx = (fx - x0 as f32).clamp(0.0, 1.0);
        let ty = (fy - y0 as f32).clamp(0.0, 1.0);
        let at = |x: i32, y: i32| self.data[base + (y * n + x) as usize];
        let top = at(x0, y0) + tx * (at(x1, y0) - at(x0, y0));
        let bot = at(x0, y1) + tx * (at(x1, y1) - at(x0, y1));
        top + ty * (bot - top)
    }

    pub fn ground(&self, uv: [f32; 2]) -> f32 {
        self.sample(0, uv)
    }

    pub fn smooth(&self, uv: [f32; 2]) -> f32 {
        self.sample(1, uv)
    }

    /// The three band masks at a point, in band order.
    pub fn zones(&self, uv: [f32; 2]) -> [f32; 3] {
        [self.sample(2, uv), self.sample(3, uv), self.sample(4, uv)]
    }
}

/// Draw a stroke list into masks. Deterministic, and a pure function of the
/// list — replaying a document, undoing, and loading a file all take this same
/// path, so all three agree by construction rather than by care.
pub fn rasterize(strokes: &[Stroke]) -> Masks {
    let strokes = sanitize_strokes(strokes);
    if strokes.is_empty() {
        return Masks::blank();
    }
    let mut masks = Masks {
        data: vec![0.0; CHANNELS * CHANNEL_LEN],
        live: [false; CHANNELS],
    };
    // One scratch plane, reused. It holds the stroke currently being drawn,
    // because a stroke composites with `max` against itself and by addition
    // against everything before it — the two rules need two buffers.
    let mut cover = vec![0.0f32; CHANNEL_LEN];
    for stroke in &strokes {
        let channel = stroke.target.channel();
        masks.live[channel] = true;
        draw(&mut cover, stroke);
        let base = channel * CHANNEL_LEN;
        let flow = stroke.brush.flow;
        for (i, c) in cover.iter_mut().enumerate() {
            if *c > 0.0 {
                let m = &mut masks.data[base + i];
                *m = (*m + *c * flow).clamp(-1.0, 1.0);
                *c = 0.0;
            }
        }
    }
    masks
}

/// The stroke's own coverage: the brush falloff applied to the distance from
/// the path. Written segment by segment into a shared plane with `max`, so
/// only the texels a segment can reach are visited and the whole polyline
/// still comes out as one union.
fn draw(cover: &mut [f32], stroke: &Stroke) {
    let n = PAINT_RES as i32;
    let r = stroke.brush.radius;
    // uv → texel-centre space, matching `Masks::sample`.
    let to_texel = |u: f32| u * (n - 1) as f32;
    let scale = (n - 1) as f32;
    let pts = &stroke.points;
    let segments = pts.len().max(2) - 1;
    for s in 0..segments {
        let a = pts[s.min(pts.len() - 1)];
        let b = pts[(s + 1).min(pts.len() - 1)];
        let (ax, ay) = (to_texel(a[0]), to_texel(a[1]));
        let (bx, by) = (to_texel(b[0]), to_texel(b[1]));
        let rt = r * scale;
        let x0 = (ax.min(bx) - rt).floor().max(0.0) as i32;
        let x1 = (ax.max(bx) + rt).ceil().min((n - 1) as f32) as i32;
        let y0 = (ay.min(by) - rt).floor().max(0.0) as i32;
        let y1 = (ay.max(by) + rt).ceil().min((n - 1) as f32) as i32;
        if x1 < x0 || y1 < y0 {
            continue;
        }
        let (ex, ey) = (bx - ax, by - ay);
        let len2 = ex * ex + ey * ey;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let (px, py) = (x as f32 - ax, y as f32 - ay);
                // Nearest point on the segment, clamped to its ends — which is
                // what joins consecutive segments into one rounded path with
                // no seam at the elbow.
                let t = if len2 > 0.0 {
                    ((px * ex + py * ey) / len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let (dx, dy) = (px - t * ex, py - t * ey);
                let dist = (dx * dx + dy * dy).sqrt() / scale;
                let c = stroke.brush.falloff(dist);
                let slot = &mut cover[(y * n + x) as usize];
                if c > *slot {
                    *slot = c;
                }
            }
        }
    }
}

/// How deep a full-strength ground stroke digs, as a fraction of the terrain's
/// own relief.
///
/// Relative rather than absolute for the same reason the talus threshold is a
/// slope: the generator's output range depends on its octaves and its
/// landform, so a fixed height would be a gouge on a plain and a scratch on a
/// mountain range. A quarter of the relief is a stroke you can see at once and
/// still need several of to build a hill.
pub const GROUND_DEPTH: f32 = 0.25;

/// How much of the local average a full-strength smooth stroke pulls toward,
/// per application. Deliberately short of 1: a smooth brush that reaches the
/// blurred surface in one pass is a flatten brush, and flattening is a
/// different tool with a different meaning.
pub const SMOOTH_RATE: f32 = 0.6;

/// Raise and carve, in place, in the heights' own units.
///
/// `span` is the terrain's current relief — see [`GROUND_DEPTH`]. Runs before
/// the bedding operator and the erosion filter, so benches follow the shape
/// you sculpted and gullies cut down into it rather than being laid across it.
pub fn apply_ground(data: &mut [f32], size: u32, masks: &Masks, span: f32) {
    if !masks.has(0) {
        return;
    }
    let inv = 1.0 / (size.max(2) - 1) as f32;
    for y in 0..size {
        for x in 0..size {
            let uv = [x as f32 * inv, y as f32 * inv];
            data[(y * size + x) as usize] += masks.ground(uv) * span * GROUND_DEPTH;
        }
    }
}

/// Soften, in place. One pass of a 3×3 box average, mixed in by the mask.
///
/// A box rather than a Gaussian because the mask already controls the reach:
/// painting a wider stroke, or the same stroke twice, is how you ask for more
/// smoothing, and a wider kernel would be a second control for the same thing.
pub fn apply_smooth(data: &mut [f32], size: u32, masks: &Masks) {
    if !masks.has(1) {
        return;
    }
    let n = size as i32;
    let src = data.to_vec();
    let inv = 1.0 / (size.max(2) - 1) as f32;
    let at = |x: i32, y: i32| src[(y.clamp(0, n - 1) * n + x.clamp(0, n - 1)) as usize];
    for y in 0..n {
        for x in 0..n {
            let uv = [x as f32 * inv, y as f32 * inv];
            let w = masks.smooth(uv) * SMOOTH_RATE;
            if w <= 0.0 {
                continue;
            }
            let mut sum = 0.0;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    sum += at(x + dx, y + dy);
                }
            }
            let i = (y * n + x) as usize;
            data[i] = src[i] + (sum / 9.0 - src[i]) * w;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(target: PaintTarget, pts: &[[f32; 2]]) -> Stroke {
        Stroke {
            target,
            brush: Brush::default(),
            points: pts.to_vec(),
        }
    }

    #[test]
    fn nothing_painted_is_the_identity() {
        let m = rasterize(&[]);
        assert!(m.is_blank());
        assert_eq!(m.ground([0.5, 0.5]), 0.0);
        assert_eq!(m.zones([0.5, 0.5]), [0.0; 3]);
        let mut heights = vec![0.3f32; 64 * 64];
        let before = heights.clone();
        apply_ground(&mut heights, 64, &m, 1.0);
        apply_smooth(&mut heights, 64, &m);
        assert_eq!(heights, before);
    }

    #[test]
    fn a_stroke_is_strongest_under_the_path_and_gone_outside_it() {
        let s = stroke(PaintTarget::Ground, &[[0.5, 0.5]]);
        let m = rasterize(std::slice::from_ref(&s));
        let centre = m.ground([0.5, 0.5]);
        assert!(
            (centre - s.brush.flow).abs() < 1e-3,
            "centre should reach the flow, got {centre}"
        );
        assert!(m.ground([0.5 + s.brush.radius * 0.5, 0.5]) < centre);
        assert!(m.ground([0.5 + s.brush.radius * 1.2, 0.5]).abs() < 1e-6);
    }

    /// The property the whole stroke-list design rests on. A path sampled
    /// densely and the same path sampled sparsely must rasterize to the same
    /// mask, because the pointer's sample rate is a property of the machine
    /// and the document has to mean the same thing on every machine.
    #[test]
    fn how_fast_the_pointer_was_sampled_does_not_change_the_mask() {
        let coarse: Vec<[f32; 2]> = (0..=4).map(|i| [0.2 + i as f32 * 0.15, 0.5]).collect();
        let fine: Vec<[f32; 2]> = (0..=60).map(|i| [0.2 + i as f32 * 0.01, 0.5]).collect();
        let a = rasterize(&[stroke(PaintTarget::Ground, &coarse)]);
        let b = rasterize(&[stroke(PaintTarget::Ground, &fine)]);
        let worst = (0..CHANNEL_LEN)
            .map(|i| (a.slice(0, 1)[i] - b.slice(0, 1)[i]).abs())
            .fold(0.0f32, f32::max);
        // Not bit-identity: the two runs project onto segments with different
        // endpoints, so the same perpendicular distance is reached by a
        // different sum. Equal to within rounding is the honest claim, and it
        // is the one that matters — a millionth of a mask value is four orders
        // of magnitude below anything the eye or the filter can act on.
        assert!(worst < 1e-5, "same path, different sampling: worst {worst}");
    }

    /// And the other half of it: drawing slowly must not dig deeper than
    /// drawing quickly. One stroke lays its brush down once.
    #[test]
    fn one_stroke_never_exceeds_its_flow() {
        // A path that doubles back over itself many times.
        let mut pts = Vec::new();
        for i in 0..40 {
            pts.push([0.5 + (i % 2) as f32 * 0.001, 0.5]);
        }
        let m = rasterize(&[stroke(PaintTarget::Ground, &pts)]);
        assert!(m.ground([0.5, 0.5]) <= Brush::default().flow + 1e-6);
    }

    #[test]
    fn separate_strokes_build_up_and_clamp() {
        let one = stroke(PaintTarget::Ground, &[[0.5, 0.5]]);
        let many = vec![one.clone(); 6];
        let m = rasterize(&many);
        assert!(m.ground([0.5, 0.5]) > one.brush.flow);
        assert!(m.ground([0.5, 0.5]) <= 1.0 + 1e-6);
    }

    #[test]
    fn hardness_moves_the_edge_without_moving_the_rim() {
        let mk = |hardness: f32| {
            let mut s = stroke(PaintTarget::Ground, &[[0.5, 0.5]]);
            s.brush.hardness = hardness;
            rasterize(&[s])
        };
        let soft = mk(0.0);
        let hard = mk(1.0);
        let mid = [0.5 + Brush::default().radius * 0.5, 0.5];
        assert!(hard.ground(mid) > soft.ground(mid), "hard should hold up");
        let out = [0.5 + Brush::default().radius * 1.05, 0.5];
        assert!(soft.ground(out).abs() < 1e-6 && hard.ground(out).abs() < 1e-6);
    }

    #[test]
    fn a_negative_stroke_carves() {
        let mut s = stroke(PaintTarget::Ground, &[[0.5, 0.5]]);
        s.brush.flow = -0.8;
        let m = rasterize(&[s]);
        assert!(m.ground([0.5, 0.5]) < -0.5);
        let mut heights = vec![0.5f32; 64 * 64];
        apply_ground(&mut heights, 64, &m, 1.0);
        assert!(heights[32 * 64 + 32] < 0.5);
    }

    #[test]
    fn smooth_has_no_negative_half() {
        let mut s = stroke(PaintTarget::Smooth, &[[0.5, 0.5]]);
        s.brush.flow = -0.8;
        let m = rasterize(&[s]);
        assert!(m.smooth([0.5, 0.5]) > 0.0);
    }

    #[test]
    fn smoothing_reduces_roughness_only_where_it_was_painted() {
        let size = 64u32;
        let mut heights: Vec<f32> = (0..size * size)
            .map(|i| if (i / 3) % 2 == 0 { 0.4 } else { 0.6 })
            .collect();
        let before = heights.clone();
        let mut s = stroke(PaintTarget::Smooth, &[[0.25, 0.25]]);
        s.brush.radius = 0.1;
        s.brush.flow = 1.0;
        let m = rasterize(&[s]);
        apply_smooth(&mut heights, size, &m);
        let rough = |d: &[f32], x: u32, y: u32| {
            let i = (y * size + x) as usize;
            (d[i] - d[i + 1]).abs()
        };
        assert!(
            rough(&heights, 16, 16) < rough(&before, 16, 16),
            "painted corner should have smoothed"
        );
        assert_eq!(
            rough(&heights, 48, 48),
            rough(&before, 48, 48),
            "unpainted corner should be untouched"
        );
    }

    #[test]
    fn targets_round_trip_through_their_word() {
        for t in PaintTarget::ALL {
            assert_eq!(PaintTarget::from_word(t.word()), Some(t));
            let json = serde_json::to_string(&t).unwrap();
            assert_eq!(serde_json::from_str::<PaintTarget>(&json).unwrap(), t);
        }
        assert_eq!(PaintTarget::from_word("mountain"), None);
    }

    #[test]
    fn each_target_writes_only_its_own_channel() {
        for t in PaintTarget::ALL {
            let m = rasterize(&[stroke(t, &[[0.5, 0.5]])]);
            for c in 0..CHANNELS {
                assert_eq!(m.has(c), c == t.channel(), "{} wrote channel {c}", t.word());
            }
        }
    }

    #[test]
    fn sanitize_tames_a_hostile_document() {
        let hostile = vec![
            Stroke {
                target: PaintTarget::Zone(200),
                brush: Brush {
                    radius: f32::NAN,
                    hardness: 12.0,
                    flow: -50.0,
                },
                points: vec![[f32::INFINITY, 0.0], [0.5, 0.5]],
            },
            stroke(PaintTarget::Ground, &[]),
        ];
        let clean = sanitize_strokes(&hostile);
        assert_eq!(clean.len(), 1, "the empty stroke should have been dropped");
        let s = &clean[0];
        assert_eq!(s.target, PaintTarget::Zone(0));
        assert!(s.brush.radius >= MIN_RADIUS && s.brush.hardness <= 1.0);
        assert_eq!(s.brush.flow, -1.0);
        assert_eq!(s.points, vec![[0.5, 0.5]]);
        // And it still rasterizes to something finite.
        assert!(rasterize(&hostile).zones([0.5, 0.5])[0].is_finite());
    }

    #[test]
    fn the_stroke_and_point_caps_hold() {
        let many = vec![stroke(PaintTarget::Ground, &[[0.5, 0.5]]); MAX_STROKES + 40];
        assert_eq!(sanitize_strokes(&many).len(), MAX_STROKES);
        let long = stroke(PaintTarget::Ground, &vec![[0.5, 0.5]; MAX_POINTS + 40]);
        assert_eq!(sanitize_strokes(&[long])[0].points.len(), MAX_POINTS);
    }

    #[test]
    fn a_path_only_grows_when_the_pointer_has_actually_moved() {
        let s = Stroke::new(PaintTarget::Ground, Brush::default(), [0.5, 0.5]);
        assert!(!s.wants_point([0.5, 0.5]));
        assert!(!s.wants_point([0.5 + MIN_POINT_STEP * 0.4, 0.5]));
        assert!(s.wants_point([0.5 + MIN_POINT_STEP * 1.1, 0.5]));
    }

    #[test]
    fn painting_off_the_edge_still_leans_onto_it() {
        let s = stroke(PaintTarget::Ground, &[[-0.05, 0.5]]);
        let m = rasterize(&[s]);
        assert!(
            m.ground([0.0, 0.5]) > 0.1,
            "a stroke centred just off the map should still reach it"
        );
    }

    #[test]
    fn rasterizing_is_a_pure_function_of_the_list() {
        let s = vec![
            stroke(PaintTarget::Ground, &[[0.2, 0.3], [0.7, 0.8]]),
            stroke(PaintTarget::Zone(2), &[[0.4, 0.4]]),
        ];
        assert_eq!(rasterize(&s), rasterize(&s));
    }
}
