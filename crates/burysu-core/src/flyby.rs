//! Camera paths — the flyby (FR-AST, ASSISTANT.md §6).
//!
//! A path is a handful of control points and a Catmull-Rom spline through them,
//! sampled by normalized time. Catmull-Rom rather than a Bézier because the
//! control points are *on* the curve: a semantic generator that wants to pass
//! over a particular saddle can say so by putting a point there, instead of
//! solving for handles that happen to bend the curve near it.
//!
//! The generators are where the semantics live. "Orbit" and "fly over" are
//! geometry and need nothing but the map's extent, but "fly through the valley"
//! needs to know where the valleys *are* — so it reads the heightmap, the same
//! way `water level=valley_floor` does. Every path is also clamped above the
//! ground it crosses, because a camera path that clips through a ridge is not a
//! flyby, it is a bug with a duration.

use crate::terrain::Heightmap;

/// Which path to build. Mirrors `burysu_muse::dsl::FlybyKind`, kept separate so
/// the core does not depend on the assistant crate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PathKind {
    /// Circle the terrain, looking in at its middle.
    #[default]
    Orbit,
    /// Cross the map at height, looking ahead and down.
    Flyover,
    /// Follow the low ground, close to it, looking along the way out.
    ThroughValley,
}

impl PathKind {
    pub fn from_word(w: &str) -> Self {
        match w {
            "flyover" | "over" => PathKind::Flyover,
            "through_valley" | "valley" => PathKind::ThroughValley,
            _ => PathKind::Orbit,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            PathKind::Orbit => "orbit",
            PathKind::Flyover => "flyover",
            PathKind::ThroughValley => "through_valley",
        }
    }
}

/// One camera keyframe: where it is and what it looks at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Keyframe {
    pub eye: [f32; 3],
    pub target: [f32; 3],
}

/// A sampled camera path.
#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    pub kind: PathKind,
    pub duration_s: f32,
    /// Control points, in order. At least two.
    pub keys: Vec<Keyframe>,
    /// True when the path returns to where it started, so the spline wraps and
    /// the loop has no seam.
    pub closed: bool,
}

/// The terrain's footprint: x and z run [-1, 1], y from 0 to `height_scale`.
const HALF: f32 = 1.0;
/// How far above the ground the camera is kept, in world units. Enough that a
/// gully wall crossing the path does not swallow the lens.
const CLEARANCE: f32 = 0.045;

impl Path {
    /// Build a path. `heights` is the terrain as displayed — the valley
    /// generator needs it, and every generator uses it to stay above ground.
    pub fn build(
        kind: PathKind,
        duration_s: f32,
        heights: Option<&Heightmap>,
        height_scale: f32,
    ) -> Self {
        let duration_s = if duration_s.is_finite() {
            duration_s.clamp(2.0, 120.0)
        } else {
            12.0
        };
        let (mut keys, closed) = match kind {
            PathKind::Orbit => (orbit(height_scale), true),
            PathKind::Flyover => (flyover(height_scale), false),
            PathKind::ThroughValley => (through_valley(heights, height_scale), false),
        };
        if let Some(hm) = heights {
            for k in &mut keys {
                let ground = sample_height(hm, k.eye[0], k.eye[2]) * height_scale;
                k.eye[1] = k.eye[1].max(ground + CLEARANCE);
            }
        }
        let mut path = Self {
            kind,
            duration_s,
            keys,
            closed,
        };
        if let Some(hm) = heights {
            path.lift_above(hm, height_scale);
        }
        path
    }

    /// Raise the control points until the *curve* clears the ground, not just
    /// the points on it.
    ///
    /// Clearing each key is not enough and the difference is not subtle: the
    /// valley path deliberately puts its keys in the lowest ground it can
    /// find, and the spline between two such points sails straight through
    /// whatever ridge separates them. So the curve is sampled, and where it is
    /// buried the two keys bracketing that stretch are lifted by the deficit.
    /// A few rounds converge because every round strictly raises the curve.
    fn lift_above(&mut self, hm: &Heightmap, height_scale: f32) {
        const SAMPLES: usize = 512;
        const ROUNDS: usize = 12;
        let n = self.keys.len();
        if n < 2 {
            return;
        }
        let segments = if self.closed { n } else { n - 1 };
        for _ in 0..ROUNDS {
            let mut lift = vec![0.0f32; n];
            let mut worst = 0.0f32;
            for i in 0..=SAMPLES {
                let t = i as f32 / SAMPLES as f32;
                let k = self.at(t);
                let ground = sample_height(hm, k.eye[0], k.eye[2]) * height_scale;
                let deficit = ground + CLEARANCE - k.eye[1];
                if deficit <= 0.0 {
                    continue;
                }
                worst = worst.max(deficit);
                let seg = ((t * segments as f32).floor() as usize).min(segments - 1);
                for key in [seg, (seg + 1) % n] {
                    lift[key] = lift[key].max(deficit);
                }
            }
            if worst <= 0.0 {
                return;
            }
            for (k, l) in self.keys.iter_mut().zip(&lift) {
                // A little over the deficit: the spline's overshoot means
                // lifting by exactly the shortfall converges slowly.
                k.eye[1] += l * 1.35;
            }
        }
    }

    /// The camera at normalized time `t ∈ [0, 1]`.
    pub fn at(&self, t: f32) -> Keyframe {
        let t = t.clamp(0.0, 1.0);
        let n = self.keys.len();
        if n == 0 {
            return Keyframe {
                eye: [0.0, 1.0, 2.0],
                target: [0.0; 3],
            };
        }
        if n == 1 {
            return self.keys[0];
        }
        // Segments: a closed path has one per key (the last wraps); an open one
        // has one fewer.
        let segments = if self.closed { n } else { n - 1 };
        let u = t * segments as f32;
        let i = (u.floor() as usize).min(segments - 1);
        let f = u - i as f32;
        let idx = |k: isize| -> &Keyframe {
            if self.closed {
                &self.keys[k.rem_euclid(n as isize) as usize]
            } else {
                &self.keys[(k.clamp(0, n as isize - 1)) as usize]
            }
        };
        let (p0, p1, p2, p3) = (
            idx(i as isize - 1),
            idx(i as isize),
            idx(i as isize + 1),
            idx(i as isize + 2),
        );
        Keyframe {
            eye: catmull3(p0.eye, p1.eye, p2.eye, p3.eye, f),
            target: catmull3(p0.target, p1.target, p2.target, p3.target, f),
        }
    }
}

/// Uniform Catmull-Rom. The tangent at each point is half the chord across it,
/// which is what makes the curve pass through every control point.
fn catmull(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * ((2.0 * p1)
        + (-p0 + p2) * t
        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
        + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
}

fn catmull3(p0: [f32; 3], p1: [f32; 3], p2: [f32; 3], p3: [f32; 3], t: f32) -> [f32; 3] {
    [
        catmull(p0[0], p1[0], p2[0], p3[0], t),
        catmull(p0[1], p1[1], p2[1], p3[1], t),
        catmull(p0[2], p1[2], p2[2], p3[2], t),
    ]
}

/// Bilinear height at a world (x, z) in [-1, 1]², normalized to [0, 1].
/// Matches what `pick.rs` and the shaders do, so the path clears the surface
/// that is actually drawn.
fn sample_height(hm: &Heightmap, x: f32, z: f32) -> f32 {
    let n = hm.size as f32 - 1.0;
    let u = ((x + 1.0) * 0.5 * n).clamp(0.0, n);
    let v = ((z + 1.0) * 0.5 * n).clamp(0.0, n);
    let (u0, v0) = (u.floor() as u32, v.floor() as u32);
    let (u1, v1) = ((u0 + 1).min(hm.size - 1), (v0 + 1).min(hm.size - 1));
    let (fu, fv) = (u - u0 as f32, v - v0 as f32);
    let a = hm.get(u0, v0) + (hm.get(u1, v0) - hm.get(u0, v0)) * fu;
    let b = hm.get(u0, v1) + (hm.get(u1, v1) - hm.get(u0, v1)) * fu;
    a + (b - a) * fv
}

fn orbit(height_scale: f32) -> Vec<Keyframe> {
    // Eight points around a circle wide enough to hold the whole map in frame,
    // rising and falling a little so the loop is not a turntable.
    let target = [0.0, height_scale * 0.35, 0.0];
    (0..8)
        .map(|i| {
            let a = std::f32::consts::TAU * i as f32 / 8.0;
            let sway = (a * 2.0).sin() * 0.12;
            Keyframe {
                eye: [a.cos() * 2.3, height_scale * (1.15 + sway), a.sin() * 2.3],
                target,
            }
        })
        .collect()
}

fn flyover(height_scale: f32) -> Vec<Keyframe> {
    // In from one corner, out over the far one, looking a little ahead of
    // where it is — which is what makes a flyover read as travel rather than
    // as a dolly.
    let h = height_scale * 1.35;
    (0..6)
        .map(|i| {
            let s = i as f32 / 5.0;
            let x = -1.7 + s * 3.4;
            let z = -1.2 + s * 2.4;
            Keyframe {
                eye: [x, h, z],
                target: [x + 0.8, height_scale * 0.25, z + 0.6],
            }
        })
        .collect()
}

/// Follow the low ground.
///
/// The map is divided into slices across one axis, and in each slice the path
/// takes the *lowest* point — which is where the water went, so it is where a
/// valley is. Without a heightmap there is nothing to follow and this degrades
/// to a straight low pass, which is still a reasonable answer to "fly through
/// it" and is what the offline case gets.
fn through_valley(heights: Option<&Heightmap>, height_scale: f32) -> Vec<Keyframe> {
    const SLICES: usize = 7;
    let Some(hm) = heights else {
        return (0..SLICES)
            .map(|i| {
                let s = i as f32 / (SLICES - 1) as f32;
                let z = -HALF + s * 2.0 * HALF;
                Keyframe {
                    eye: [0.0, height_scale * 0.45, z],
                    target: [0.0, height_scale * 0.35, z + 0.6],
                }
            })
            .collect();
    };

    let n = hm.size;
    let mut points = Vec::with_capacity(SLICES);
    for i in 0..SLICES {
        let s = i as f32 / (SLICES - 1) as f32;
        let row = ((s * (n - 1) as f32) as u32).min(n - 1);
        // Lowest cell in this row, taken over a stride so a single pit does not
        // pull the whole path sideways.
        let mut best = (f32::MAX, n / 2);
        let stride = (n / 64).max(1);
        let mut x = 0;
        while x < n {
            let h = hm.get(x, row);
            if h < best.0 {
                best = (h, x);
            }
            x += stride;
        }
        let wx = best.1 as f32 / (n - 1) as f32 * 2.0 - 1.0;
        let wz = row as f32 / (n - 1) as f32 * 2.0 - 1.0;
        points.push((wx, wz, best.0));
    }

    (0..SLICES)
        .map(|i| {
            let (x, z, h) = points[i];
            // Look at the next point along, so the camera turns into the valley
            // ahead of it rather than staring at a wall.
            let (tx, tz, th) = points[(i + 1).min(SLICES - 1)];
            Keyframe {
                eye: [x, h * height_scale + CLEARANCE * 2.0, z],
                target: [tx, th * height_scale, tz],
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::{Heightmap as Hm, NoiseParams};

    fn terrain() -> Hm {
        Hm::generate(128, &NoiseParams::default())
    }

    /// Catmull-Rom's defining property, and the reason it was chosen: the curve
    /// goes through its control points, so a generator can place one where it
    /// wants the camera to be.
    #[test]
    fn the_path_passes_through_its_keys() {
        let p = Path::build(PathKind::Flyover, 10.0, None, 0.55);
        let segments = p.keys.len() - 1;
        for (i, k) in p.keys.iter().enumerate() {
            let t = i as f32 / segments as f32;
            let got = p.at(t);
            for axis in 0..3 {
                assert!(
                    (got.eye[axis] - k.eye[axis]).abs() < 1e-4,
                    "key {i} axis {axis}: {} vs {}",
                    got.eye[axis],
                    k.eye[axis]
                );
            }
        }
    }

    /// A closed orbit has no seam: the end is the start, and the motion across
    /// the join is no more abrupt than anywhere else.
    #[test]
    fn an_orbit_closes_smoothly() {
        let p = Path::build(PathKind::Orbit, 10.0, None, 0.55);
        assert!(p.closed);
        let a = p.at(0.0);
        let b = p.at(1.0);
        for axis in 0..3 {
            assert!(
                (a.eye[axis] - b.eye[axis]).abs() < 1e-4,
                "orbit does not close on axis {axis}"
            );
        }
        // Step size just before the join and just after it, compared.
        let step = |t: f32| {
            let x = p.at(t);
            let y = p.at(t + 0.002);
            (0..3)
                .map(|i| (y.eye[i] - x.eye[i]).powi(2))
                .sum::<f32>()
                .sqrt()
        };
        let (across, elsewhere) = (step(0.999), step(0.5));
        assert!(
            across < elsewhere * 3.0 + 1e-4,
            "kink at the join: {across} vs {elsewhere}"
        );
    }

    /// A camera path that clips through a ridge is not a flyby.
    #[test]
    fn no_path_goes_underground() {
        let hm = terrain();
        let hs = 0.55;
        for kind in [PathKind::Orbit, PathKind::Flyover, PathKind::ThroughValley] {
            let p = Path::build(kind, 10.0, Some(&hm), hs);
            for i in 0..=400 {
                let t = i as f32 / 400.0;
                let k = p.at(t);
                let ground = sample_height(&hm, k.eye[0], k.eye[2]) * hs;
                assert!(
                    k.eye[1] > ground,
                    "{kind:?} at t={t:.3}: eye y {} is under ground {ground}",
                    k.eye[1]
                );
            }
        }
    }

    /// The valley path follows the low ground rather than the average ground —
    /// that is the whole of what makes it a valley path and not a straight line.
    #[test]
    fn the_valley_path_finds_the_low_ground() {
        let hm = terrain();
        let mean = hm.data.iter().sum::<f32>() / hm.data.len() as f32;
        let p = Path::build(PathKind::ThroughValley, 10.0, Some(&hm), 0.55);
        let along = p
            .keys
            .iter()
            .map(|k| sample_height(&hm, k.eye[0], k.eye[2]))
            .sum::<f32>()
            / p.keys.len() as f32;
        assert!(
            along < mean * 0.75,
            "the valley path averages {along:.3} against a map mean of {mean:.3}"
        );
    }

    /// Durations are clamped, and a hostile one does not produce a path that
    /// divides by zero on playback.
    #[test]
    fn duration_is_bounded() {
        for d in [f32::NAN, -5.0, 0.0, 1e9] {
            let p = Path::build(PathKind::Orbit, d, None, 0.55);
            assert!(
                p.duration_s >= 2.0 && p.duration_s <= 120.0,
                "{d} → {}",
                p.duration_s
            );
        }
    }
}
