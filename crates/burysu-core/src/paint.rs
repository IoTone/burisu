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
//! **The brush moves the ground and nothing else.** Two channels, both signed:
//! height displaces, relief changes how sharp the displacement is. That is the
//! whole tool, and the limit is deliberate (ADR 0003).
//!
//! A brush is a *direct* instrument: you push the ground, the ground moves, and
//! the result is under the cursor while you draw it. A target that changed
//! which *rule* governed a region would be an indirect one — what you got would
//! depend on parameters in another panel — so the feedback loop would run
//! through something you cannot see while drawing. Those belong to the operator
//! that owns them, as a mask edited where that operator is edited. Nothing else
//! in the renderer reads these masks.

use serde::{Deserialize, Serialize};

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

/// Height and relief. Both signed, so two channels carry four verbs.
pub const CHANNELS: usize = 2;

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
/// Two, both signed. **Height** moves the ground up or down; **relief** makes
/// what is already there sharper or softer. Between them they are the two
/// independent things a hand can do to a surface — where it is, and how
/// crisply it is cut — and there is no third that is not a rule in disguise.
///
/// The sign is not a second control. A brush that could only add would need a
/// separate erase brush, an eraser that behaves differently from the thing it
/// erases, and twice the panel; one signed number and a ± toggle is the same
/// four verbs with half the vocabulary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub enum PaintTarget {
    /// Raise where the flow is positive, carve where it is negative.
    Ground,
    /// Soften where the flow is positive, sharpen where it is negative — the
    /// same nine-tap kernel run forwards or backwards, so one number and one
    /// pass cover both. Sharpening is the exact inverse operation, not a
    /// different filter chosen to look opposite.
    Smooth,
    /// **Not a target.** Three band words are still accepted when reading a
    /// document, so an older file opens rather than failing; the strokes are
    /// dropped by [`sanitize_strokes`], nothing downstream ever sees one, and
    /// the next save has them gone.
    Zone(u8),
}

/// Band words accepted when reading a document, so a file written against an
/// older stroke list opens. Not `erosion::ZONE_NAMES`: that is the erosion
/// filter's own vocabulary and the two are not connected.
const LEGACY_ZONE_WORDS: [&str; 3] = ["lowland", "montane", "alpine"];

impl PaintTarget {
    /// Every target, in the order the panel lists them.
    pub const ALL: [PaintTarget; CHANNELS] = [PaintTarget::Ground, PaintTarget::Smooth];

    /// The one word that names this target everywhere — the panel, the
    /// assistant's vocabulary, the transcript, and the document.
    pub fn word(&self) -> &'static str {
        match self {
            PaintTarget::Ground => "ground",
            PaintTarget::Smooth => "smooth",
            PaintTarget::Zone(b) => {
                LEGACY_ZONE_WORDS[(*b as usize).min(LEGACY_ZONE_WORDS.len() - 1)]
            }
        }
    }

    pub fn from_word(word: &str) -> Option<PaintTarget> {
        match word {
            // The panel labels these `height` and `relief`; the stored
            // words did not change with it, because renaming them would have
            // cost every saved scene its painting to buy nothing. Both
            // spellings parse, so a hand-written line can use either.
            "ground" | "height" | "displace" => Some(PaintTarget::Ground),
            "smooth" | "relief" | "sharpen" | "soften" => Some(PaintTarget::Smooth),
            other => LEGACY_ZONE_WORDS
                .iter()
                .position(|n| *n == other)
                .map(|b| PaintTarget::Zone(b as u8)),
        }
    }

    /// Index into a [`Masks`] channel, or `None` for a target that no longer
    /// has one. Only [`PaintTarget::Zone`] answers `None`, and only long enough
    /// to be dropped by [`sanitize_strokes`].
    pub fn channel(&self) -> Option<usize> {
        match self {
            PaintTarget::Ground => Some(0),
            PaintTarget::Smooth => Some(1),
            PaintTarget::Zone(_) => None,
        }
    }

    /// Whether the sign of the flow means anything for this target. Both live
    /// targets are signed; the method stays because the panel asks, and
    /// because a third target that was not would be a real answer rather than
    /// an impossible one.
    pub fn is_signed(&self) -> bool {
        self.channel().is_some()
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
        let target = self.target;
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
/// A stroke aimed at something that is not a channel is dropped here rather
/// than anywhere later, so nothing downstream has to know such a thing can
/// exist.
pub fn sanitize_strokes(strokes: &[Stroke]) -> Vec<Stroke> {
    strokes
        .iter()
        .filter(|s| s.target.channel().is_some())
        .take(MAX_STROKES)
        .map(Stroke::sanitized)
        .filter(|s| !s.points.is_empty() && s.brush.flow != 0.0)
        .collect()
}

/// The rasterized painting: two channels at [`PAINT_RES`]², laid out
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
        // `sanitize_strokes` above has already dropped every target without a
        // channel, so this cannot skip anything a caller expected to be drawn.
        let Some(channel) = stroke.target.channel() else {
            continue;
        };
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
/// How many times the relief kernel runs.
///
/// One pass of a nine-tap average at [`SMOOTH_RATE`] takes local relief to
/// about 62% of what it was — a real change, and far too small to be a *tool*.
/// A brush you have to stroke six times before you can see it did anything is
/// a brush people conclude is broken. Four passes reach 36%, which is
/// unmistakably softer while still leaving the landform intact.
///
/// Iteration rather than a wider kernel or a higher rate: a wider kernel costs
/// taps quadratically, and a rate near one overshoots into ringing on the
/// sharpen half, where the same pass runs backwards.
pub const SMOOTH_PASSES: u32 = 4;

pub fn apply_smooth(data: &mut [f32], size: u32, masks: &Masks) {
    for _ in 0..SMOOTH_PASSES {
        apply_smooth_once(data, size, masks);
    }
}

fn apply_smooth_once(data: &mut [f32], size: u32, masks: &Masks) {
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
            // Signed. Positive walks the texel toward the local mean, which is
            // a blur; negative walks it away, which is the same kernel run
            // backwards — an unsharp mask, and the exact inverse rather than a
            // second filter chosen to look opposite. `SMOOTH_RATE` bounds the
            // step at well under one, so running it backwards amplifies the
            // local deviation instead of diverging.
            let w = masks.smooth(uv) * SMOOTH_RATE;
            if w == 0.0 {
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
        assert_eq!(m.smooth([0.5, 0.5]), 0.0);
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

    /// Relief is one kernel with a sign, so sharpening has to be the exact
    /// inverse of softening rather than a second filter chosen to look
    /// opposite. One pass each way over the same rough ground, measured as the
    /// mean departure from the local average inside the painted disc: softening
    /// takes it down, sharpening takes it up, and the unpainted rest of the map
    /// does not move either way.
    #[test]
    fn sharpening_is_softening_run_backwards() {
        let size = 64u32;
        let n = size as usize;
        let rough: Vec<f32> = (0..size * size)
            .map(|i| if i % 2 == 0 { 0.45 } else { 0.55 })
            .collect();
        // How far each texel sits from the mean of its four neighbours,
        // averaged over a window. That is what "rough" means here, and it is
        // exactly the quantity the kernel moves.
        let relief = |h: &[f32], cx: usize, cy: usize| {
            let mut acc = 0.0f32;
            let mut count = 0.0f32;
            for y in cy - 4..=cy + 4 {
                for x in cx - 4..=cx + 4 {
                    let i = y * n + x;
                    let avg = (h[i - 1] + h[i + 1] + h[i - n] + h[i + n]) * 0.25;
                    acc += (h[i] - avg).abs();
                    count += 1.0;
                }
            }
            acc / count
        };

        let run = |flow: f32| {
            let mut s = stroke(PaintTarget::Smooth, &[[0.5, 0.5]]);
            s.brush.radius = 0.2;
            s.brush.flow = flow;
            let m = rasterize(&[s]);
            let mut h = rough.clone();
            apply_smooth(&mut h, size, &m);
            h
        };
        let softened = run(1.0);
        let sharpened = run(-1.0);

        let (cx, cy) = (n / 2, n / 2);
        let was = relief(&rough, cx, cy);
        assert!(
            relief(&softened, cx, cy) < was * 0.9,
            "softening left the ground as rough as it found it: {} vs {was}",
            relief(&softened, cx, cy)
        );
        assert!(
            relief(&sharpened, cx, cy) > was * 1.1,
            "sharpening did not add relief: {} vs {was}",
            relief(&sharpened, cx, cy)
        );
        // Well outside the brush, neither pass touched anything.
        for (name, h) in [("softened", &softened), ("sharpened", &sharpened)] {
            assert!(
                (relief(h, 8, 8) - relief(&rough, 8, 8)).abs() < 1e-6,
                "{name} reached a corner the brush never covered"
            );
        }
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
                assert_eq!(
                    m.has(c),
                    Some(c) == t.channel(),
                    "{} wrote channel {c}",
                    t.word()
                );
            }
        }
    }

    #[test]
    fn sanitize_tames_a_hostile_document() {
        let hostile = vec![
            Stroke {
                target: PaintTarget::Ground,
                brush: Brush {
                    radius: f32::NAN,
                    hardness: 12.0,
                    flow: -50.0,
                },
                points: vec![[f32::INFINITY, 0.0], [0.5, 0.5]],
            },
            stroke(PaintTarget::Ground, &[]),
            // A band stroke from a document written before the brush was cut
            // back to height and relief.
            stroke(PaintTarget::Zone(1), &[[0.25, 0.25]]),
        ];
        let clean = sanitize_strokes(&hostile);
        assert_eq!(
            clean.len(),
            1,
            "the empty stroke and the legacy band stroke should both be gone"
        );
        let s = &clean[0];
        assert_eq!(s.target, PaintTarget::Ground);
        assert!(s.brush.radius >= MIN_RADIUS && s.brush.hardness <= 1.0);
        assert_eq!(s.brush.flow, -1.0);
        assert_eq!(s.points, vec![[0.5, 0.5]]);
        // And it still rasterizes to something finite.
        assert!(rasterize(&hostile).ground([0.5, 0.5]).is_finite());
    }

    /// A document written when the brush had five channels still opens, and
    /// the three that no longer exist leave with it rather than becoming
    /// strokes on a channel they were never meant for.
    #[test]
    fn a_document_from_the_five_channel_brush_still_loads() {
        let json = r#"[
            {"target":"ground","brush":{"radius":0.1,"hardness":0.4,"flow":0.7},"points":[[0.5,0.5]]},
            {"target":"alpine","brush":{"radius":0.1,"hardness":0.4,"flow":1.0},"points":[[0.2,0.2]]},
            {"target":"lowland","brush":{"radius":0.1,"hardness":0.4,"flow":-1.0},"points":[[0.8,0.8]]}
        ]"#;
        let strokes: Vec<Stroke> = serde_json::from_str(json).expect("old documents must load");
        assert_eq!(strokes.len(), 3, "all three parsed");
        let clean = sanitize_strokes(&strokes);
        assert_eq!(clean.len(), 1, "only the height stroke survives");
        assert_eq!(clean[0].target, PaintTarget::Ground);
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
