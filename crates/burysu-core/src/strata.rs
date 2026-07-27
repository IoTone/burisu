//! Sedimentary bedding — the operator that turns a mountain into a mesa.
//!
//! Fractal noise makes one landform: a mountain. Every generator in the stack
//! makes a *different* mountain, but they are all mountains, because they are
//! all self-similar, and self-similarity is what erosion by water in soft rock
//! produces. Canyons and mesas do not come from that. They come from flat-lying
//! rock beds of different hardness laid down in sequence, where the hard beds
//! hold a vertical face and the soft ones retreat under them. What you see is
//! the *stratigraphy*, not the drainage.
//!
//! So this is not another noise. It is a transfer function on height: quantise
//! the surface into bands, give each band a flat tread and a short steep riser,
//! and blend back some of the original relief so the result is bedded rock and
//! not a contour map. Applied before the erosion filter, so gullies cut down
//! *through* the benches the way they do in the real thing.
//!
//! The one control that decides whether it reads as geology is the tilt. Beds
//! are almost never level — they were laid down flat and then the land moved —
//! and horizontal bands on a hill trace its contours, which reads as a
//! topographic map rather than as rock. Tilt the bedding plane a few degrees
//! and the same bands cut across the slopes at an angle, and the illusion
//! arrives immediately.
//!
//! Like everything else in the filter chain this has a WGSL twin
//! (`burysu-gpu/src/erosion.wgsl`) compared against it in tests.

use serde::{Deserialize, Serialize};

/// Bedded-rock shaping. Three controls, and `amount = 0` is off.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Strata {
    /// How much of the terracing to apply, 0..1. Never 1 in practice: pure
    /// terracing is a staircase with no rock left on it, and the point of
    /// blending the original back in is that the beds keep their weathering.
    pub amount: f32,
    /// Beds across the full height range. Few and thick is Monument Valley;
    /// many and thin is the Grand Canyon's Redwall.
    pub steps: f32,
    /// Dip of the bedding plane, as a height offset across the map. Zero lays
    /// the beds level, which traces the terrain's own contours and reads as a
    /// map; anything else reads as rock.
    pub tilt: f32,
}

impl Default for Strata {
    fn default() -> Self {
        Self {
            amount: 0.70,
            steps: 9.0,
            tilt: 0.35,
        }
    }
}

impl Strata {
    pub fn sanitized(&self) -> Self {
        let f = |v: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { lo };
        Self {
            amount: f(self.amount, 0.0, 1.0),
            steps: f(self.steps, 2.0, 48.0),
            tilt: f(self.tilt, -1.5, 1.5),
        }
    }

    /// Nothing to do — the chain can skip the pass entirely.
    pub fn is_off(&self) -> bool {
        self.amount <= 0.0
    }
}

/// Fraction of each band given over to the riser. The rest is tread. Small
/// enough that the face reads as a cliff, wide enough that it is not a crack
/// one texel across, which at any map size aliases into a dotted line.
pub const RISER: f32 = 0.34;

/// The riser profile: flat for most of the band, then a smooth climb.
///
/// Smoothstep and not a hard step, and ascending edges only — a descending
/// `smoothstep` is undefined in the lowered HLSL/GLSL intrinsic and several
/// drivers return a flat zero for it (docs/WEBGPU-PLATFORM-NOTES.md).
fn riser(f: f32) -> f32 {
    let t = ((f - (1.0 - RISER)) / RISER).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Height offset of the bedding plane at a point. The beds dip along the
/// map's diagonal, which is the one direction that is not axis-aligned with
/// anything else in the pipeline — a dip along x or z lines the benches up
/// with the heightmap's own rows and they start to look like an artifact.
fn dip(uv: [f32; 2], p: &Strata) -> f32 {
    p.tilt * 0.5 * ((uv[0] - 0.5) + (uv[1] - 0.5))
}

/// One point. `height` is normalized to [0,1]; the result is in the same
/// units, and stays within the original range plus about one band.
///
/// Continuity matters more than it looks: `band + riser(f)` reaches exactly
/// `band + 1` as `f → 1`, which is what `riser(0) = 0` gives at the start of
/// the next band, so the surface has no seam at a bed boundary. A quantiser
/// that did not close that gap would crack the terrain along every bed.
pub fn stratify(height: f32, uv: [f32; 2], p: &Strata) -> f32 {
    if p.amount <= 0.0 {
        return height;
    }
    let d = dip(uv, p);
    let v = (height + d) * p.steps;
    let band = v.floor();
    let terraced = (band + riser(v - band)) / p.steps - d;
    height + (terraced - height) * p.amount
}

/// The whole grid, in place. `data` must already be normalized to [0,1].
pub fn apply(data: &mut [f32], size: u32, params: &Strata) {
    let p = params.sanitized();
    if p.is_off() {
        return;
    }
    let inv = 1.0 / size as f32;
    for y in 0..size {
        for x in 0..size {
            let i = (y * size + x) as usize;
            data[i] = stratify(data[i], [x as f32 * inv, y as f32 * inv], &p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> Strata {
        Strata::default().sanitized()
    }

    /// The surface must not crack. A quantiser whose band value does not
    /// reach the next band's floor leaves a gap at every bed boundary, which
    /// on a terrain is a hairline cliff running right around the map.
    #[test]
    fn the_bands_join_up() {
        let p = params();
        let mut prev = stratify(0.0, [0.5, 0.5], &p);
        for i in 1..=4000 {
            let h = i as f32 / 4000.0;
            let v = stratify(h, [0.5, 0.5], &p);
            assert!(
                v - prev >= -1e-6,
                "not monotonic at {h}: {prev} then {v} — the beds overhang"
            );
            assert!(
                v - prev < 0.02,
                "jump of {} at {h} — the surface cracks at a bed",
                v - prev
            );
            prev = v;
        }
    }

    /// Terracing has to actually flatten things: most of the height range
    /// should end up on a tread, not on a riser.
    #[test]
    fn most_of_the_range_lands_on_a_tread() {
        let p = Strata {
            amount: 1.0,
            ..params()
        };
        let mut flat = 0;
        let n = 2000;
        for i in 0..n {
            let h = i as f32 / n as f32;
            let step = 1.0 / n as f32;
            let d = stratify(h + step, [0.5, 0.5], &p) - stratify(h, [0.5, 0.5], &p);
            if d < step * 0.25 {
                flat += 1;
            }
        }
        let share = flat as f32 / n as f32;
        assert!(
            share > 0.5,
            "only {share:.2} of the range is level — that is not bedding"
        );
    }

    /// Zero amount is exactly the identity, so the control's own zero is a
    /// real off switch rather than "very nearly off".
    #[test]
    fn zero_amount_changes_nothing() {
        let p = Strata {
            amount: 0.0,
            ..params()
        };
        for i in 0..100 {
            let h = i as f32 / 100.0;
            assert_eq!(stratify(h, [0.3, 0.7], &p), h);
        }
    }

    /// Tilt is what stops the bands tracing contour lines: at the same height
    /// in two places, the bed must land differently.
    #[test]
    fn tilt_moves_the_beds_across_the_map() {
        let level = Strata {
            tilt: 0.0,
            ..params()
        };
        let dipping = params();
        let h = 0.5;
        assert_eq!(
            stratify(h, [0.1, 0.1], &level),
            stratify(h, [0.9, 0.9], &level),
            "level beds should be the same height everywhere"
        );
        assert!(
            (stratify(h, [0.1, 0.1], &dipping) - stratify(h, [0.9, 0.9], &dipping)).abs() > 1e-3,
            "dipping beds landed at the same place on both sides of the map"
        );
    }

    #[test]
    fn sanitize_tames_hostile_params() {
        let bad = Strata {
            amount: f32::NAN,
            steps: -5.0,
            tilt: f32::INFINITY,
        }
        .sanitized();
        assert!(bad.amount.is_finite() && bad.steps >= 2.0 && bad.tilt.is_finite());
    }
}
