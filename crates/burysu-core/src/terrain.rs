//! Heightmap generation. CPU reference implementation of the noise stack —
//! the WGSL compute versions (M1) are validated against this (FSD §7).

/// A square heightmap with values normalized to [0, 1].
pub struct Heightmap {
    pub size: u32,
    pub data: Vec<f32>,
}

#[derive(Clone, Copy, Debug)]
pub struct FbmParams {
    pub seed: u32,
    pub octaves: u32,
    pub frequency: f32,
    pub lacunarity: f32,
    pub gain: f32,
    /// Ridged multifractal (mountains) instead of plain fBm (rolling hills).
    pub ridged: bool,
}

impl Default for FbmParams {
    fn default() -> Self {
        Self {
            seed: 0,
            octaves: 8,
            frequency: 2.0,
            lacunarity: 2.0,
            gain: 0.5,
            ridged: true,
        }
    }
}

impl Heightmap {
    pub fn generate(size: u32, params: &FbmParams) -> Self {
        let mut data = Vec::with_capacity((size * size) as usize);
        let inv = 1.0 / size as f32;
        let mut min = f32::MAX;
        let mut max = f32::MIN;
        for z in 0..size {
            for x in 0..size {
                let h = fbm(x as f32 * inv, z as f32 * inv, params);
                min = min.min(h);
                max = max.max(h);
                data.push(h);
            }
        }
        // Normalize to [0, 1] so downstream code (water levels, color ramps)
        // can reason in scene-relative terms.
        let range = (max - min).max(f32::EPSILON);
        for h in &mut data {
            *h = (*h - min) / range;
        }
        Self { size, data }
    }

    pub fn get(&self, x: u32, z: u32) -> f32 {
        self.data[(z * self.size + x) as usize]
    }
}

fn fbm(x: f32, y: f32, p: &FbmParams) -> f32 {
    let mut freq = p.frequency;
    let mut amp = 1.0;
    let mut sum = 0.0;
    for octave in 0..p.octaves {
        let n = value_noise(x * freq, y * freq, p.seed.wrapping_add(octave));
        let n = if p.ridged {
            // Ridged: fold around the midline so crests become sharp ridges.
            let r = 1.0 - (2.0 * n - 1.0).abs();
            r * r
        } else {
            n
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
fn lattice(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8da6b343)
        ^ (y as u32).wrapping_mul(0xd8163841)
        ^ seed.wrapping_mul(0xcb1ab31f);
    h ^= h >> 13;
    h = h.wrapping_mul(0x7feb352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846ca68b);
    h ^= h >> 16;
    (h & 0x00ff_ffff) as f32 / 0x0100_0000 as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_for_seed() {
        let a = Heightmap::generate(64, &FbmParams::default());
        let b = Heightmap::generate(64, &FbmParams::default());
        assert_eq!(a.data, b.data);
    }

    #[test]
    fn different_seeds_differ() {
        let a = Heightmap::generate(64, &FbmParams::default());
        let b = Heightmap::generate(
            64,
            &FbmParams {
                seed: 1,
                ..FbmParams::default()
            },
        );
        assert_ne!(a.data, b.data);
    }

    #[test]
    fn normalized_range() {
        let h = Heightmap::generate(128, &FbmParams::default());
        assert!(h.data.iter().all(|v| (0.0..=1.0).contains(v)));
        assert!(h.data.iter().any(|v| *v < 0.05));
        assert!(h.data.iter().any(|v| *v > 0.95));
    }
}
