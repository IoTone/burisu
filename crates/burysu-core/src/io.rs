//! Persistence: heightmap import/export as 16-bit grayscale PNG (M1) and
//! the versioned `.burysu` scene document (FR-DOC-1; M2).
//! 16-bit PNG keeps quantization error below 1/65535 — invisible after the
//! renderer's height scaling — while staying openable in any image editor.

use serde::{Deserialize, Serialize};

use crate::scene::Scene;
use crate::Heightmap;

/// Bump when the schema changes shape incompatibly; loaders accept files
/// with `version <= FORMAT_VERSION` (forward compatibility via refusal with
/// a clear message, FR-DOC-1).
pub const FORMAT_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct SceneFile {
    version: u32,
    scene: Scene,
}

/// Standard-alphabet base64 encode (padding included) — shared by the
/// heightmap embedding (FR-DOC-1) and its consumers; one less dependency.
pub fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let acc = (u32::from(chunk[0]) << 16)
            | (u32::from(chunk.get(1).copied().unwrap_or(0)) << 8)
            | u32::from(chunk.get(2).copied().unwrap_or(0));
        out.push(ALPHABET[(acc >> 18) as usize & 63] as char);
        out.push(ALPHABET[(acc >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(acc >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[acc as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Base64 decode (standard alphabet, whitespace/padding tolerant).
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => u32::from(c - b'A'),
            b'a'..=b'z' => u32::from(c - b'a') + 26,
            b'0'..=b'9' => u32::from(c - b'0') + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        })
    };
    let bytes: Vec<u8> = s.bytes().filter(|b| !b" \n\r\t=".contains(b)).collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        let mut acc = 0u32;
        for (i, b) in chunk.iter().enumerate() {
            acc |= val(*b)? << (18 - 6 * i);
        }
        let n = chunk.len();
        if n >= 2 {
            out.push((acc >> 16) as u8);
        }
        if n >= 3 {
            out.push((acc >> 8) as u8);
        }
        if n == 4 {
            out.push(acc as u8);
        }
    }
    Some(out)
}

/// Serialize a scene to `.burysu` (versioned JSON).
pub fn save_scene(scene: &Scene) -> String {
    serde_json::to_string_pretty(&SceneFile {
        version: FORMAT_VERSION,
        scene: scene.clone(),
    })
    .expect("scene serialization cannot fail")
}

/// Parse a `.burysu` document.
pub fn load_scene(json: &str) -> Result<Scene, String> {
    let file: SceneFile =
        serde_json::from_str(json).map_err(|e| format!("not a valid .burysu file: {e}"))?;
    if file.version > FORMAT_VERSION {
        return Err(format!(
            "this file is version {} but this build reads up to version {} — \
             update burysu to open it",
            file.version, FORMAT_VERSION
        ));
    }
    Ok(file.scene)
}

impl Heightmap {
    /// Encode as 16-bit grayscale PNG. Values are clamped to [0, 1].
    pub fn to_png16(&self) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut bytes, self.size, self.size);
            enc.set_color(png::ColorType::Grayscale);
            enc.set_depth(png::BitDepth::Sixteen);
            let mut writer = enc.write_header().map_err(|e| e.to_string())?;
            let mut raw = Vec::with_capacity(self.data.len() * 2);
            for h in &self.data {
                let v = (h.clamp(0.0, 1.0) * 65535.0).round() as u16;
                raw.extend_from_slice(&v.to_be_bytes());
            }
            writer.write_image_data(&raw).map_err(|e| e.to_string())?;
        }
        Ok(bytes)
    }

    /// Decode a square grayscale PNG (8- or 16-bit) into a heightmap.
    pub fn from_png(bytes: &[u8]) -> Result<Self, String> {
        let decoder = png::Decoder::new(bytes);
        let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
        if info.width != info.height {
            return Err(format!(
                "heightmap must be square, got {}×{}",
                info.width, info.height
            ));
        }
        if info.color_type != png::ColorType::Grayscale {
            return Err(format!(
                "heightmap must be grayscale, got {:?}",
                info.color_type
            ));
        }
        let n = (info.width * info.height) as usize;
        let data = match info.bit_depth {
            png::BitDepth::Eight => buf[..n].iter().map(|b| *b as f32 / 255.0).collect(),
            png::BitDepth::Sixteen => buf[..n * 2]
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]) as f32 / 65535.0)
                .collect(),
            other => return Err(format!("unsupported bit depth {other:?}")),
        };
        Ok(Self {
            size: info.width,
            data,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{Command, Document};
    use crate::scene::{ObjectKind, Sky, TerrainSource, Transform};
    use crate::{Heightmap, NoiseKind, NoiseParams};

    /// Deterministic RNG for property-style tests (no dev-dependency):
    /// same integer mix as the terrain lattice hash.
    struct Rng(u32);
    impl Rng {
        fn next(&mut self) -> u32 {
            self.0 = self.0.wrapping_mul(0x7feb352d).wrapping_add(0x9e3779b9);
            let mut h = self.0;
            h ^= h >> 15;
            h = h.wrapping_mul(0x846ca68b);
            h ^ (h >> 16)
        }
        fn f32(&mut self) -> f32 {
            (self.next() & 0x00ff_ffff) as f32 / 0x0100_0000 as f32
        }
    }

    fn random_kind(rng: &mut Rng) -> ObjectKind {
        match rng.next() % 8 {
            0 => ObjectKind::Terrain {
                source: TerrainSource::Procedural(NoiseParams {
                    kind: [
                        NoiseKind::Fbm,
                        NoiseKind::Ridged,
                        NoiseKind::Billow,
                        NoiseKind::DiamondSquare,
                    ][(rng.next() % 4) as usize],
                    seed: rng.next(),
                    octaves: 1 + rng.next() % 10,
                    frequency: rng.f32() * 8.0,
                    lacunarity: 1.5 + rng.f32(),
                    gain: rng.f32(),
                    landform: crate::Landform {
                        shape: crate::LandShape::ALL[(rng.next() % 6) as usize],
                        amount: rng.f32(),
                        radius: 0.2 + rng.f32(),
                        warp: rng.f32(),
                    },
                }),
                size: 64 << (rng.next() % 4),
                height_scale: rng.f32(),
                material: String::new(),
                strata: None,
                erosion: None,
                vegetation: None,
                thermal_passes: 0,
                hydraulic_passes: 0,
                paint: Vec::new(),
            },
            1 => ObjectKind::WaterPlane { level: rng.f32() },
            2 => ObjectKind::GroundPlane,
            3 => ObjectKind::Sphere,
            4 => ObjectKind::Cube,
            5 => ObjectKind::PointLight {
                color: [rng.f32(), rng.f32(), rng.f32()],
                intensity: rng.f32() * 10.0,
            },
            6 => ObjectKind::Camera {
                fov_deg: 20.0 + rng.f32() * 90.0,
            },
            _ => ObjectKind::Torus,
        }
    }

    /// Property-style: 50 randomized documents, each built through the
    /// command API, must survive save→load byte-exactly — including id
    /// allocation state (fresh ids after load never collide).
    #[test]
    fn burysu_roundtrip_random_scenes() {
        for case in 0..50u32 {
            let mut rng = Rng(case.wrapping_mul(0x9e37_79b9) + 1);
            let mut doc = Document::default();
            for i in 0..(1 + rng.next() % 12) {
                let kind = random_kind(&mut rng);
                doc.dispatch(Command::AddObject {
                    name: format!("obj-{i}"),
                    kind,
                    transform: Transform {
                        translation: [rng.f32(), rng.f32(), rng.f32()],
                        rotation: [rng.f32(); 3],
                        scale: [0.1 + rng.f32(); 3],
                    },
                })
                .unwrap();
            }
            // Half the cases carry custom sky params, exercising the
            // Option<SkyParams> round-trip; the rest stay preset-linked.
            let params = if case % 2 == 0 {
                let mut p = crate::Sky::preset_params("dusk");
                p.fog_density = rng.f32();
                p.cloud_coverage = rng.f32();
                p.cloud_scale = 0.5 + rng.f32();
                Some(p)
            } else {
                None
            };
            doc.dispatch(Command::SetSky {
                sky: Sky {
                    preset: "dusk".into(),
                    sun_azimuth: rng.f32() * 360.0,
                    sun_elevation: rng.f32() * 90.0,
                    params,
                },
            })
            .unwrap();

            let json = save_scene(&doc.scene);
            let mut loaded = load_scene(&json).unwrap();
            assert_eq!(loaded, doc.scene, "case {case}");

            let fresh = loaded.allocate_id();
            assert!(
                loaded.objects.iter().all(|o| o.id != fresh),
                "case {case}: id reuse after load"
            );
        }
    }

    #[test]
    fn rejects_future_versions_with_clear_message() {
        let err = load_scene(r#"{"version": 999, "scene": {"sky": {"preset": "x", "sun_azimuth": 0.0, "sun_elevation": 0.0}, "objects": [], "next_id": 0}}"#)
            .unwrap_err();
        assert!(err.contains("version 999"), "{err}");
    }

    #[test]
    fn rejects_garbage() {
        assert!(load_scene("not json").is_err());
        assert!(load_scene(r#"{"scene": {}}"#).is_err());
    }

    #[test]
    fn png16_roundtrip() {
        let a = Heightmap::generate(64, &NoiseParams::default());
        let png = a.to_png16().unwrap();
        let b = Heightmap::from_png(&png).unwrap();
        assert_eq!(a.size, b.size);
        let max_err = a
            .data
            .iter()
            .zip(&b.data)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0f32, f32::max);
        assert!(max_err <= 1.0 / 65535.0, "max_err {max_err}");
    }

    #[test]
    fn rejects_non_square() {
        let mut bytes = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut bytes, 4, 2);
            enc.set_color(png::ColorType::Grayscale);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header()
                .unwrap()
                .write_image_data(&[0; 8])
                .unwrap();
        }
        assert!(Heightmap::from_png(&bytes).is_err());
    }
}
