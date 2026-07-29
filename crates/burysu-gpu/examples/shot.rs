//! Render one offscreen frame to a PNG, for looking at.
//!
//! The golden-pixel tests assert properties; this is for the questions that
//! only have an answer by eye — does the water read as water, does the
//! shoreline land where the ground does, is the palette right at dusk.
//!
//! ```sh
//! cargo run -p burysu-gpu --example shot -- /tmp/shot.png [scene] [sky]
//! ```
//!
//! `scene` is one of `lake`, `terrain`, `objects`, or any starter-scene name;
//! `sky` is any sky preset. `SHOT_PITCH` and `SHOT_DIST` move the camera, and
//! `SHOT_SHORE` overrides a starter scene's beach width — the shore is a
//! multiplier over four passes at once, so whether it still reads as a beach at
//! each end of its range is a question only the eye answers.

use burysu_core::{
    Command, Document, ErosionFilter, NoiseParams, ObjectKind, Sky, Strata, TerrainSource,
    Transform, Vegetation,
};
use burysu_gpu::{OrbitCamera, Renderer};

const W: u32 = 960;
const H: u32 = 600;

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap_or_else(|| "/tmp/shot.png".into());
    let scene_name = args.next().unwrap_or_else(|| "lake".into());
    let sky_name = args.next().unwrap_or_else(|| "clear-day".into());

    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let mut renderer = pollster::block_on(Renderer::new_offscreen(&instance, W, H))?;

    let mut doc = Document::default();
    doc.dispatch(Command::SetSky {
        // `with_preset`, not a bare rename: with a physical atmosphere the
        // preset's *sun elevation* is what makes it that time of day.
        sky: Sky::default().with_preset(&sky_name),
    })
    .map_err(|e| e.to_string())?;

    // A starter-scene name renders that scene as the rail would build it.
    if burysu_core::SCENE_PRESETS
        .iter()
        .any(|p| p.id == scene_name)
    {
        for c in burysu_core::scene_preset(&scene_name, &doc.scene) {
            doc.dispatch(c).map_err(|e| e.to_string())?;
        }
        // A starter scene's own water, widened or narrowed.
        if let Ok(v) = std::env::var("SHOT_SHORE") {
            let shore: f32 = v.parse().unwrap_or(1.0);
            let ids: Vec<_> = doc
                .scene
                .objects
                .iter()
                .filter_map(|o| match o.kind {
                    ObjectKind::WaterPlane { level, .. } => Some((o.id, level)),
                    _ => None,
                })
                .collect();
            for (id, level) in ids {
                doc.dispatch(Command::SetKind {
                    id,
                    kind: ObjectKind::WaterPlane { level, shore },
                })
                .map_err(|e| e.to_string())?;
            }
        }
        renderer.sync_scene(&doc.scene)?;
        let camera = OrbitCamera {
            pitch: env_f32("SHOT_PITCH", 0.32),
            dist: env_f32("SHOT_DIST", 2.1),
            ..OrbitCamera::default()
        };
        let _ = pollster::block_on(renderer.render_offscreen(&camera, 1.0, false))?;
        let pixels = pollster::block_on(renderer.render_offscreen(&camera, 1.0, false))?;
        return write_png(&path, &pixels);
    }

    doc.dispatch(Command::AddObject {
        name: "terrain".into(),
        kind: ObjectKind::Terrain {
            source: TerrainSource::Procedural(if scene_name == "mesa" {
                NoiseParams {
                    kind: burysu_core::NoiseKind::Fbm,
                    octaves: 4,
                    ..NoiseParams::default()
                }
            } else {
                NoiseParams::default()
            }),
            size: 512,
            height_scale: 0.55,
            material: if scene_name == "mesa" {
                "desert".into()
            } else {
                "verdant".into()
            },
            strata: (scene_name == "mesa").then_some(Strata {
                amount: 0.9,
                steps: 8.0,
                tilt: 0.4,
            }),
            erosion: Some(ErosionFilter {
                ..ErosionFilter::default()
            }),
            vegetation: (scene_name != "mesa").then(Vegetation::default),
            thermal_passes: 0,
            hydraulic_passes: 0,
            paint: Vec::new(),
        },
        transform: Transform::default(),
    })
    .map_err(|e| e.to_string())?;

    if scene_name == "lake" {
        // The level a `water level=valley_floor` line would resolve to.
        doc.dispatch(Command::AddObject {
            name: "water".into(),
            kind: ObjectKind::water(0.34),
            transform: Transform::default(),
        })
        .map_err(|e| e.to_string())?;
    }
    if scene_name == "objects" {
        for (i, kind) in [ObjectKind::Sphere, ObjectKind::Cube, ObjectKind::Torus]
            .into_iter()
            .enumerate()
        {
            doc.dispatch(Command::AddObject {
                name: format!("obj{i}"),
                kind,
                transform: Transform {
                    translation: [i as f32 * 0.5 - 0.5, 0.7, 0.0],
                    ..Transform::default()
                },
            })
            .map_err(|e| e.to_string())?;
        }
    }

    renderer.sync_scene(&doc.scene)?;
    let camera = OrbitCamera {
        pitch: std::env::var("SHOT_PITCH")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.32),
        dist: std::env::var("SHOT_DIST")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(2.1),
        ..OrbitCamera::default()
    };
    // Two frames: the first settles the shadow map, the second is the picture.
    let _ = pollster::block_on(renderer.render_offscreen(&camera, 1.0, false))?;
    let pixels = pollster::block_on(renderer.render_offscreen(&camera, 1.0, false))?;

    write_png(&path, &pixels)
}

fn env_f32(name: &str, fallback: f32) -> f32 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(fallback)
}

fn write_png(path: &str, pixels: &[u8]) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), W, H);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .and_then(|mut w| w.write_image_data(pixels))
        .map_err(|e| e.to_string())?;
    println!("{path}");
    Ok(())
}
