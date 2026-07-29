//! Heightmap generation. CPU reference implementation of the noise stack —
//! the WGSL compute versions in burysu-gpu are validated against this
//! (FSD §7): same seed ⇒ same terrain, within float tolerance.

/// A square heightmap with values normalized to [0, 1].
pub struct Heightmap {
    pub size: u32,
    pub data: Vec<f32>,
}

use serde::{Deserialize, Serialize};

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

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct NoiseParams {
    pub kind: NoiseKind,
    pub seed: u32,
    pub octaves: u32,
    pub frequency: f32,
    pub lacunarity: f32,
    pub gain: f32,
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
    if params.kind == NoiseKind::DiamondSquare {
        return diamond_square(size, params);
    }
    let inv = 1.0 / size as f32;
    let mut data = Vec::with_capacity((size * size) as usize);
    for z in 0..size {
        for x in 0..size {
            data.push(fbm(x as f32 * inv, z as f32 * inv, params));
        }
    }
    data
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

fn fbm(x: f32, y: f32, p: &NoiseParams) -> f32 {
    let mut freq = p.frequency;
    let mut amp = 1.0;
    let mut sum = 0.0;
    for octave in 0..p.octaves {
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

pub const EROSION_TALUS: f32 = 0.006;
pub const EROSION_RATE_THERMAL: f32 = 0.5;
pub const EROSION_RATE_HYDRAULIC: f32 = 0.30;

/// CPU reference for the WGSL erosion kernels (validated by burysu-gpu
/// tests, same contract as the noise stack). One call = `passes` full-grid
/// relaxation passes with clamped edges; mass-conserving by construction
/// (every transfer is computed identically by both cells of a pair).
pub fn erode_reference(data: &mut [f32], size: u32, kind: ErosionKind, passes: u32) {
    let n = size as i32;
    let at = |d: &[f32], x: i32, y: i32| -> f32 {
        d[(y.clamp(0, n - 1) * n + x.clamp(0, n - 1)) as usize]
    };
    let xfer = |from: f32, to: f32| -> f32 {
        let d = from - to;
        match kind {
            ErosionKind::Thermal => (d - EROSION_TALUS).max(0.0) * EROSION_RATE_THERMAL * 0.25,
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
