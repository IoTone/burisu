//! Heightmap generation. CPU reference implementation of the noise stack —
//! the WGSL compute versions in burysu-gpu are validated against this
//! (FSD §7): same seed ⇒ same terrain, within float tolerance.

/// A square heightmap with values normalized to [0, 1].
pub struct Heightmap {
    pub size: u32,
    pub data: Vec<f32>,
}

use serde::{Deserialize, Serialize};

use crate::landform::{self, Landform};

/// Which generator shapes the terrain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoiseKind {
    /// Plain fractional Brownian motion: rolling hills.
    Fbm,
    /// Ridged multifractal: sharp mountain crests.
    #[default]
    Ridged,
    /// Billow: bulbous, cloud-like mounds.
    Billow,
    /// Midpoint displacement on a wrapping (tileable) power-of-two lattice.
    /// O(n²) with no per-pixel octave loop, so it stays CPU-side; the three
    /// spectral kinds above also exist as WGSL compute kernels.
    DiamondSquare,
}

/// Which of the generator's four controls a given [`NoiseKind`] actually
/// reads, and what to call the amplitude one.
///
/// The engine declares this so the panel cannot drift from it. A control that
/// does nothing is worse than a missing one: it invites you to move it,
/// watch nothing happen, and conclude the tool is broken — and it is the *same*
/// argument that took the erosion filter from thirteen parameters to seven
/// (ADR 0002), applied to a case where the answer depends on which generator
/// is selected rather than on a measurement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoiseControls {
    pub octaves: bool,
    pub frequency: bool,
    pub lacunarity: bool,
    /// Every kind reads the amplitude falloff; only its name changes.
    pub gain_label: &'static str,
}

impl NoiseKind {
    /// The controls this kind reads. `noise_controls_are_honest` holds it to
    /// the truth by measurement rather than by review.
    pub fn controls(self) -> NoiseControls {
        match self {
            // Midpoint displacement builds the grid by halving, so there is no
            // octave loop to count, no base frequency to start it at and no
            // ratio to step it by — the grid's own size decides all three. The
            // one thing it does read is how fast the displacement shrinks per
            // level, which is what roughness means for this algorithm.
            NoiseKind::DiamondSquare => NoiseControls {
                octaves: false,
                frequency: false,
                lacunarity: false,
                gain_label: "roughness",
            },
            // The three summed-fractal kinds share one loop and read all four.
            _ => NoiseControls {
                octaves: true,
                frequency: true,
                lacunarity: true,
                gain_label: "gain",
            },
        }
    }

    /// Every kind, in the order the panel lists them.
    pub const ALL: [NoiseKind; 4] = [
        NoiseKind::Ridged,
        NoiseKind::Fbm,
        NoiseKind::Billow,
        NoiseKind::DiamondSquare,
    ];

    /// The word the document, the DSL and the panel all spell this with.
    pub fn word(self) -> &'static str {
        match self {
            NoiseKind::Ridged => "ridged",
            NoiseKind::Fbm => "fbm",
            NoiseKind::Billow => "billow",
            NoiseKind::DiamondSquare => "diamond_square",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NoiseParams {
    pub kind: NoiseKind,
    pub seed: u32,
    pub octaves: u32,
    pub frequency: f32,
    pub lacunarity: f32,
    pub gain: f32,
    /// Large-scale structure over the fractal — see [`crate::landform`]. The
    /// generator picks the *texture* of the relief; this picks whether the map
    /// is an island, a rift or a crater, which no choice of octaves can.
    pub landform: Landform,
}

impl Default for NoiseParams {
    fn default() -> Self {
        Self {
            kind: NoiseKind::default(),
            seed: 0,
            octaves: 8,
            frequency: 2.0,
            lacunarity: 2.0,
            gain: 0.5,
            landform: Landform::default(),
        }
    }
}

impl Heightmap {
    pub fn generate(size: u32, params: &NoiseParams) -> Self {
        let mut data = generate_raw(size, params);
        normalize01(&mut data);
        Self { size, data }
    }

    pub fn get(&self, x: u32, z: u32) -> f32 {
        self.data[(z * self.size + x) as usize]
    }

    /// Wrap raw (un-normalized) values produced elsewhere — e.g. read back
    /// from the GPU kernels — applying the same normalization as `generate`.
    pub fn from_raw(size: u32, mut data: Vec<f32>) -> Self {
        assert_eq!(data.len(), (size * size) as usize);
        normalize01(&mut data);
        Self { size, data }
    }
}

/// Raw generator output before [0,1] normalization. This is what the GPU
/// kernels produce and what the CPU/GPU validation tests compare.
pub fn generate_raw(size: u32, params: &NoiseParams) -> Vec<f32> {
    let lf = params.landform.sanitized();
    let inv = 1.0 / size as f32;
    if params.kind == NoiseKind::DiamondSquare {
        // Midpoint displacement builds the whole grid at once, so the
        // structure goes on afterwards rather than per sample. Same function,
        // same result — only the order of the loop differs.
        let mut data = diamond_square(size, params);
        if !lf.is_plain() {
            for z in 0..size {
                for x in 0..size {
                    let (u, v) = (x as f32 * inv, z as f32 * inv);
                    let i = (z * size + x) as usize;
                    data[i] = landform::shape(
                        data[i],
                        u,
                        v,
                        wobble(u, v, params.seed),
                        continent(u, v, params.seed),
                        &lf,
                    );
                }
            }
        }
        return data;
    }
    // A ceiling, not a replacement: the user's count still decides, and this
    // only stops it running octaves that cannot reach the output. Computed
    // once, not per sample, and the same number the GPU is handed.
    let octaves = params.octaves.min(effective_octaves(size, params));
    let mut data = Vec::with_capacity((size * size) as usize);
    for z in 0..size {
        for x in 0..size {
            let (u, v) = (x as f32 * inv, z as f32 * inv);
            // Warp first — the fractal is evaluated somewhere else — then
            // impose the structure at the position the sample really is, so an
            // island's shore stays on the map rather than following the warp
            // off the edge.
            let (wu, wv) = landform::warp(u, v, params.seed, lf.warp, value_noise);
            let h = fbm(wu, wv, params, octaves);
            data.push(landform::shape(
                h,
                u,
                v,
                wobble(u, v, params.seed),
                continent(u, v, params.seed),
                &lf,
            ));
        }
    }
    data
}

/// The low-frequency wiggle that keeps a structure's boundaries from being
/// drawn with a compass. Shared by every shape so one seed moves them all
/// together, and mirrored exactly in the WGSL kernel.
fn wobble(x: f32, y: f32, seed: u32) -> f32 {
    value_noise(x * 1.7 + 7.1, y * 1.7 + 2.9, seed ^ 0xc2b2_ae35)
}

/// The land/sea field: two low-frequency octaves, in [0,1]. Thresholding this
/// is what gives a coastline its bays and headlands — a radius cannot. Low
/// enough in frequency that the features it draws are *land*-sized; any finer
/// and an island's outline turns to lace.
fn continent(x: f32, y: f32, seed: u32) -> f32 {
    let a = value_noise(x * 1.55 + 31.7, y * 1.55 + 12.3, seed ^ 0x2545_f491);
    let b = value_noise(x * 3.30 + 5.9, y * 3.30 + 27.1, seed ^ 0x7fee_f5c3);
    a * 0.68 + b * 0.32
}

/// Stretch to exactly [0, 1] so downstream code (water levels, color ramps)
/// can reason in scene-relative terms.
fn normalize01(data: &mut [f32]) {
    let mut min = f32::MAX;
    let mut max = f32::MIN;
    for h in data.iter() {
        min = min.min(*h);
        max = max.max(*h);
    }
    let range = (max - min).max(f32::EPSILON);
    for h in data {
        *h = (*h - min) / range;
    }
}

/// The finest a summed fractal's features may get before they stop being
/// features: four texels across, the same figure the erosion filter uses
/// ([`crate::erosion::effective_octaves`], `MIN_TEXELS_PER_GULLY`).
const MIN_TEXELS_PER_FEATURE: f32 = 4.0;

/// How many octaves of [`NoiseParams::octaves`] can actually reach the output.
///
/// Two ceilings, and the lower one wins.
///
/// **Amplitude.** Octave *k* carries `gain^k` into a range of roughly
/// `1/(1 - gain)`, so its share falls under one 8-bit level once
/// `gain^k · (1 - gain) < 1/255`. At the default gain of 0.5 that is octave 7.
///
/// **Resolution.** Octave *k*'s lattice cell spans `size / (frequency ·
/// lacunarity^k)` texels. Past four it is not adding a feature, it is adding
/// hash noise — which a difference metric happily reports as change, and an
/// eye reports as dirt.
///
/// Both are the argument ADR 0002 made for the erosion filter's octave count:
/// a control that stops responding partway along its travel is worse than one
/// that was never offered. The difference is that the generator's *low* end is
/// a control worth having — three or four octaves is a real look — so this
/// bounds the slider rather than replacing it.
pub fn effective_octaves(size: u32, p: &NoiseParams) -> u32 {
    // Resolution: step the cell size down until a feature would be finer than
    // the map can hold. Same loop shape as the filter's.
    let lac = p.lacunarity.max(1.000_001);
    let mut texels = size as f32 / p.frequency.max(1e-3);
    let mut by_size = 0;
    while by_size < MAX_GENERATOR_OCTAVES && texels >= MIN_TEXELS_PER_FEATURE {
        texels /= lac;
        by_size += 1;
    }
    // Amplitude: the same walk, on the other quantity.
    let gain = p.gain.clamp(1e-3, 0.999);
    let mut amp = 1.0f32;
    let mut by_amp = 0;
    while by_amp < MAX_GENERATOR_OCTAVES && amp * (1.0 - gain) >= 1.0 / 255.0 {
        amp *= gain;
        by_amp += 1;
    }
    by_size.min(by_amp).clamp(1, MAX_GENERATOR_OCTAVES)
}

/// Ceiling on the generator's octave slider, before the two limits above cut
/// it further.
pub const MAX_GENERATOR_OCTAVES: u32 = 10;

/// `octaves` is passed rather than read off `p`, because the caller has
/// already cut it to what can reach the output ([`effective_octaves`]) and the
/// GPU is handed the same cut number in its uniform. One place decides, both
/// sides obey, and the parity suite has nothing to disagree about.
fn fbm(x: f32, y: f32, p: &NoiseParams, octaves: u32) -> f32 {
    let mut freq = p.frequency;
    let mut amp = 1.0;
    let mut sum = 0.0;
    for octave in 0..octaves {
        let n = value_noise(x * freq, y * freq, p.seed.wrapping_add(octave));
        let n = match p.kind {
            NoiseKind::Ridged => {
                // Fold around the midline so crests become sharp ridges.
                let r = 1.0 - (2.0 * n - 1.0).abs();
                r * r
            }
            NoiseKind::Billow => (2.0 * n - 1.0).abs(),
            _ => n,
        };
        sum += n * amp;
        freq *= p.lacunarity;
        amp *= p.gain;
    }
    sum
}

/// Value noise on an integer lattice with smoothstep interpolation.
/// Hash-based, allocation-free, and bit-exact across platforms.
fn value_noise(x: f32, y: f32, seed: u32) -> f32 {
    let xi = x.floor() as i32;
    let yi = y.floor() as i32;
    let xf = x - xi as f32;
    let yf = y - yi as f32;

    let s = |t: f32| t * t * (3.0 - 2.0 * t);
    let (u, v) = (s(xf), s(yf));

    let a = lattice(xi, yi, seed);
    let b = lattice(xi + 1, yi, seed);
    let c = lattice(xi, yi + 1, seed);
    let d = lattice(xi + 1, yi + 1, seed);

    let ab = a + u * (b - a);
    let cd = c + u * (d - c);
    ab + v * (cd - ab)
}

/// Deterministic lattice hash -> [0, 1]. (Wang/PCG-style integer mix.)
pub(crate) fn lattice(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8da6b343)
        ^ (y as u32).wrapping_mul(0xd8163841)
        ^ seed.wrapping_mul(0xcb1ab31f);
    h ^= h >> 13;
    h = h.wrapping_mul(0x7feb352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846ca68b);
    h ^= h >> 16;
    // Multiply by the reciprocal rather than divide: 2⁻²⁴ is exactly
    // representable, so this is exact in both languages by definition. WGSL
    // only guarantees division to 2.5 ULP, which would make CPU/GPU
    // bit-identity a property we happen to get rather than one we are owed.
    (h & 0x00ff_ffff) as f32 * (1.0 / 16_777_216.0)
}

/// Diamond-square (midpoint displacement) on a wrapping lattice, so `size`
/// can stay a power of two (no 2ⁿ+1 edge row) and the result tiles.
/// Displacements come from the same lattice hash as value noise, keyed by
/// level, so the output is fully seed-deterministic.
fn diamond_square(size: u32, p: &NoiseParams) -> Vec<f32> {
    assert!(
        size.is_power_of_two(),
        "diamond-square needs a power-of-two size"
    );
    let n = size as usize;
    let mut data = vec![0.0f32; n * n];
    let at = |x: usize, y: usize| (y % n) * n + (x % n);

    data[0] = lattice(0, 0, p.seed);
    let mut step = n;
    let mut amp = 1.0f32;
    let mut level = 0u32;
    while step > 1 {
        let half = step / 2;
        let disp = |x: usize, y: usize, amp: f32| {
            (lattice(x as i32, y as i32, p.seed ^ (0x9e37 + level)) - 0.5) * 2.0 * amp
        };
        // Diamond: cell centers from the four cell corners.
        for y in (0..n).step_by(step) {
            for x in (0..n).step_by(step) {
                let avg = (data[at(x, y)]
                    + data[at(x + step, y)]
                    + data[at(x, y + step)]
                    + data[at(x + step, y + step)])
                    / 4.0;
                data[at(x + half, y + half)] = avg + disp(x + half, y + half, amp);
            }
        }
        // Square: edge midpoints from their four diamond neighbors (wrapping).
        for y in (0..n).step_by(step) {
            for x in (0..n).step_by(step) {
                for (mx, my) in [(x + half, y), (x, y + half)] {
                    let avg = (data[at(mx + half, my)]
                        + data[at((mx + n) - half, my)]
                        + data[at(mx, my + half)]
                        + data[at(mx, (my + n) - half)])
                        / 4.0;
                    data[at(mx, my)] = avg + disp(mx, my, amp);
                }
            }
        }
        step = half;
        amp *= p.gain;
        level += 1;
    }
    data
}

/// Erosion kinds (M3). Thermal moves material down slopes steeper than a
/// talus angle; "hydraulic" here is a simplified superlinear downhill
/// transport (steeper ⇒ disproportionately more carried) — the full
/// water/sediment pipe model is deferred to renderer polish.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErosionKind {
    Thermal,
    Hydraulic,
}

/// Talus threshold at [`TALUS_REFERENCE_SIZE`]: the height step between
/// adjacent texels that thermal erosion will not move material below.
pub const EROSION_TALUS: f32 = 0.006;
/// The resolution [`EROSION_TALUS`] is quoted at, so that changing the map
/// size does not change what a pass means.
pub const TALUS_REFERENCE_SIZE: f32 = 256.0;

/// The talus threshold for a given map size.
///
/// The raw constant is a height difference between *adjacent texels*, which
/// makes it an implicit slope that gets shallower as the grid gets finer:
/// the same 30 thermal passes measured 33% of the roughness removed at 128²,
/// 17% at 256² and 5% at 512². A pass has to mean the same thing at every
/// resolution or a preset cannot be tuned at one size and used at another —
/// and two of the landscape presets are specified at 512².
///
/// Scaling by the reference size converts it to a true slope while leaving
/// 256² — where every existing value was tuned — exactly as it was.
///
/// **Deliberately not scaled by `height_scale`.** A real talus angle is an
/// angle in world space, so physically it would also divide by how tall the
/// terrain has been made. It does not, because `height_scale` is a *display*
/// exaggeration applied in the vertex shader — the heightmap itself never
/// changes with it — and coupling erosion to it would turn a vertical-scale
/// slider into something that reshapes the terrain. The threshold is a
/// property of the heightmap, and the height slider stays a view control.
///
/// For reference, at the default `height_scale` of 0.55 this constant implies
/// a repose angle of about 23°, which is shallower than measured scree
/// (Carson 1977 puts it near 35°, tapering toward 25–30° at the toe). That is
/// an art-direction choice, not an oversight: raising it makes the thermal
/// slider move much less material per pass, and every existing look was tuned
/// against this value.
pub fn talus_for(size: u32) -> f32 {
    EROSION_TALUS * TALUS_REFERENCE_SIZE / size.max(1) as f32
}
pub const EROSION_RATE_THERMAL: f32 = 0.5;
pub const EROSION_RATE_HYDRAULIC: f32 = 0.30;

/// CPU reference for the WGSL erosion kernels (validated by burysu-gpu
/// tests, same contract as the noise stack). One call = `passes` full-grid
/// relaxation passes with clamped edges; mass-conserving by construction
/// (every transfer is computed identically by both cells of a pair).
pub fn erode_reference(data: &mut [f32], size: u32, kind: ErosionKind, passes: u32) {
    let n = size as i32;
    let talus = talus_for(size);
    let at = |d: &[f32], x: i32, y: i32| -> f32 {
        d[(y.clamp(0, n - 1) * n + x.clamp(0, n - 1)) as usize]
    };
    let xfer = |from: f32, to: f32| -> f32 {
        let d = from - to;
        match kind {
            ErosionKind::Thermal => (d - talus).max(0.0) * EROSION_RATE_THERMAL * 0.25,
            ErosionKind::Hydraulic => d.max(0.0).powf(1.5) * EROSION_RATE_HYDRAULIC * 0.25,
        }
    };
    let mut src = data.to_vec();
    let mut dst = vec![0.0f32; src.len()];
    for _ in 0..passes {
        for y in 0..n {
            for x in 0..n {
                let h = at(&src, x, y);
                let mut delta = 0.0;
                for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    let hn = at(&src, x + dx, y + dy);
                    delta += xfer(hn, h) - xfer(h, hn);
                }
                dst[(y * n + x) as usize] = h + delta;
            }
        }
        std::mem::swap(&mut src, &mut dst);
    }
    data.copy_from_slice(&src);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_for_seed() {
        let a = Heightmap::generate(64, &NoiseParams::default());
        let b = Heightmap::generate(64, &NoiseParams::default());
        assert_eq!(a.data, b.data);
    }

    #[test]
    fn different_seeds_differ() {
        let a = Heightmap::generate(64, &NoiseParams::default());
        let b = Heightmap::generate(
            64,
            &NoiseParams {
                seed: 1,
                ..NoiseParams::default()
            },
        );
        assert_ne!(a.data, b.data);
    }

    #[test]
    fn normalized_range() {
        let h = Heightmap::generate(128, &NoiseParams::default());
        assert!(h.data.iter().all(|v| (0.0..=1.0).contains(v)));
        assert!(h.data.iter().any(|v| *v < 0.05));
        assert!(h.data.iter().any(|v| *v > 0.95));
    }

    #[test]
    fn kinds_differ() {
        let mk = |kind| {
            Heightmap::generate(
                64,
                &NoiseParams {
                    kind,
                    ..NoiseParams::default()
                },
            )
            .data
        };
        let all = [
            mk(NoiseKind::Fbm),
            mk(NoiseKind::Ridged),
            mk(NoiseKind::Billow),
            mk(NoiseKind::DiamondSquare),
        ];
        for i in 0..all.len() {
            for j in i + 1..all.len() {
                assert_ne!(all[i], all[j], "kinds {i} and {j} produced identical maps");
            }
        }
    }

    /// The talus threshold has to be a *slope*, not a height step between
    /// adjacent texels — otherwise the same pass count does visibly different
    /// work at 256² and 512², and a preset cannot be tuned at one size and
    /// used at another. Pinned by building a spike whose steepness is defined
    /// relative to the threshold and checking it behaves identically at two
    /// resolutions.
    #[test]
    fn the_talus_threshold_means_the_same_slope_at_any_resolution() {
        let spike = |size: u32, steepness: f32| -> f32 {
            let mut d = vec![0.0f32; (size * size) as usize];
            let c = (size / 2 * size + size / 2) as usize;
            d[c] = steepness * talus_for(size);
            erode_reference(&mut d, size, ErosionKind::Thermal, 4);
            d[c]
        };
        for size in [64u32, 256, 512] {
            let gentle = spike(size, 0.5);
            assert!(
                gentle > 0.499 * talus_for(size),
                "{size}²: a sub-talus spike moved ({gentle}), so the threshold                  is reading as a texel step rather than a slope"
            );
            let steep = spike(size, 6.0);
            assert!(
                steep < 5.0 * talus_for(size),
                "{size}²: a super-talus spike did not relax ({steep})"
            );
        }
    }

    #[test]
    fn erosion_conserves_mass_and_smooths() {
        for kind in [ErosionKind::Thermal, ErosionKind::Hydraulic] {
            let mut data = generate_raw(64, &NoiseParams::default());
            let before_sum: f64 = data.iter().map(|v| *v as f64).sum();
            let roughness = |d: &[f32]| -> f64 {
                let mut r = 0.0;
                for y in 0..63usize {
                    for x in 0..63usize {
                        let h = d[y * 64 + x] as f64;
                        r += (h - d[y * 64 + x + 1] as f64).abs()
                            + (h - d[(y + 1) * 64 + x] as f64).abs();
                    }
                }
                r
            };
            let before_rough = roughness(&data);
            erode_reference(&mut data, 64, kind, 20);
            let after_sum: f64 = data.iter().map(|v| *v as f64).sum();
            assert!(
                (before_sum - after_sum).abs() < 0.05,
                "{kind:?} lost mass: {before_sum} → {after_sum}"
            );
            assert!(
                roughness(&data) < before_rough * 0.95,
                "{kind:?} did not smooth"
            );
        }
    }

    /// The declaration is only worth having if it is true, and "true" here is
    /// a measurement: for each generator kind, moving a control it *claims* to
    /// read must change the terrain, and moving one it claims not to read must
    /// leave it bit-identical.
    ///
    /// This is what stops the panel from hiding a live control or showing a
    /// dead one — the failure mode that started this, where three of the four
    /// generator sliders did nothing on midpoint displacement and the only
    /// symptom was a user concluding the tool was broken.
    #[test]
    fn noise_controls_are_honest() {
        // 256² and low octave counts, so the octave ceiling
        // (`effective_octaves`) is not the thing being measured — this test is
        // about which controls a *kind* reads, not about how many octaves the
        // map can hold.
        let size = 256;
        let base = NoiseParams {
            octaves: 3,
            frequency: 2.0,
            lacunarity: 2.0,
            gain: 0.5,
            ..NoiseParams::default()
        };
        for kind in NoiseKind::ALL {
            let c = kind.controls();
            let reference = generate_raw(size, &NoiseParams { kind, ..base });
            let moved = |p: NoiseParams| {
                let other = generate_raw(size, &NoiseParams { kind, ..p });
                reference
                    .iter()
                    .zip(&other)
                    .any(|(a, b)| a.to_bits() != b.to_bits())
            };
            let cases = [
                ("octaves", c.octaves, NoiseParams { octaves: 9, ..base }),
                (
                    "frequency",
                    c.frequency,
                    NoiseParams {
                        frequency: 6.0,
                        ..base
                    },
                ),
                (
                    "lacunarity",
                    c.lacunarity,
                    NoiseParams {
                        lacunarity: 2.9,
                        ..base
                    },
                ),
                // Every kind reads the amplitude falloff, whatever it calls it.
                ("gain", true, NoiseParams { gain: 0.8, ..base }),
            ];
            for (name, claimed, params) in cases {
                let actually = moved(params);
                assert_eq!(
                    actually,
                    claimed,
                    "{}: `{name}` is {} by the generator but the panel is told {}",
                    kind.word(),
                    if actually { "read" } else { "ignored" },
                    if claimed {
                        "it is read"
                    } else {
                        "it is ignored"
                    }
                );
            }
            assert!(
                !c.gain_label.is_empty(),
                "{}: the amplitude control has no name",
                kind.word()
            );
        }
    }

    #[test]
    fn diamond_square_deterministic_and_normalized() {
        let p = NoiseParams {
            kind: NoiseKind::DiamondSquare,
            ..NoiseParams::default()
        };
        let a = Heightmap::generate(128, &p);
        let b = Heightmap::generate(128, &p);
        assert_eq!(a.data, b.data);
        assert!(a.data.iter().all(|v| (0.0..=1.0).contains(v)));
    }
}
