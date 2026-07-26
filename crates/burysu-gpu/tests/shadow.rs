//! Shadow-map correctness: an occluder between the sun and the terrain,
//! placed outside the camera frustum, must darken the frame — any pixel
//! difference it makes can only be its shadow.

use burysu_core::{Command, Document, NoiseParams, ObjectKind, TerrainSource, Transform};
use burysu_gpu::{OrbitCamera, Renderer};

#[test]
fn out_of_frame_occluder_casts_visible_shadow() {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(mut renderer) =
        pollster::block_on(async { Renderer::new_offscreen(&instance, 320, 240).await.ok() })
    else {
        eprintln!("shadow: no GPU adapter available, skipping");
        return;
    };
    let camera = OrbitCamera::default();

    let mut doc = Document::default();
    doc.dispatch(Command::AddObject {
        name: "terrain".into(),
        kind: ObjectKind::Terrain {
            source: TerrainSource::Procedural(NoiseParams::default()),
            size: 128,
            height_scale: 0.55,
            material: String::new(),
            erosion: None,
            thermal_passes: 0,
            hydraulic_passes: 0,
        },
        transform: Transform::default(),
    })
    .unwrap();
    renderer.sync_scene(&doc.scene).unwrap();
    let without = pollster::block_on(renderer.render_offscreen(&camera, 0.0, false)).unwrap();

    // Default sun: azimuth 60°, elevation 40° → direction ≈ (0.66, 0.64, 0.38).
    // A large cube at 2 × sun_dir sits far outside the default camera's view
    // (≈54° off the view axis vs a 25° half-fov) but squarely sun-side.
    let sun = doc.scene.sky.sun_direction();
    doc.dispatch(Command::AddObject {
        name: "occluder".into(),
        kind: ObjectKind::Cube,
        transform: Transform {
            translation: [sun[0] * 2.0, sun[1] * 2.0, sun[2] * 2.0],
            scale: [3.0, 3.0, 3.0],
            ..Transform::default()
        },
    })
    .unwrap();
    renderer.sync_scene(&doc.scene).unwrap();
    let with = pollster::block_on(renderer.render_offscreen(&camera, 0.0, false)).unwrap();

    assert_ne!(with, without, "occluder changed nothing — no shadows");
    let mean = |img: &[u8]| -> f64 {
        img.chunks_exact(4)
            .map(|p| p[0] as f64 + p[1] as f64 + p[2] as f64)
            .sum::<f64>()
            / (img.len() as f64 * 3.0 / 4.0)
    };
    let (m_with, m_without) = (mean(&with), mean(&without));
    assert!(
        m_with < m_without - 0.5,
        "shadow did not darken the frame: {m_with:.2} vs {m_without:.2}"
    );
}
