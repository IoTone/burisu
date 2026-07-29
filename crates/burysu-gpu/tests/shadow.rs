//! Shadow-map correctness: an occluder between the sun and the terrain,
//! placed outside the camera frustum, must darken the frame — any pixel
//! difference it makes can only be its shadow.

use burysu_core::{Command, Document, NoiseParams, ObjectKind, TerrainSource, Transform};
use burysu_gpu::{OrbitCamera, Renderer};

#[test]
fn out_of_frame_occluder_casts_visible_shadow() {
    let _gpu = burysu_gpu::gpu_test_lock();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(mut renderer) =
        pollster::block_on(async { Renderer::new_offscreen(&instance, 320, 240).await.ok() })
    else {
        burysu_gpu::no_adapter("shadow");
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
            strata: None,
            erosion: None,
            vegetation: None,
            thermal_passes: 0,
            hydraulic_passes: 0,
            paint: Vec::new(),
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

/// The sun-depth map is a function of the geometry and the sun direction, and
/// of neither the camera nor the clock. It is therefore rendered when one of
/// those changes and kept otherwise, instead of a second full pass over the
/// 256² terrain grid every frame arriving at the same texture.
///
/// The thing that can go wrong is the cache outliving its subject. This orbits
/// away and back — which must not disturb the map — and then moves the sun,
/// which must.
#[test]
fn the_cached_shadow_map_follows_the_sun_and_not_the_camera() {
    let _gpu = burysu_gpu::gpu_test_lock();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(mut renderer) =
        pollster::block_on(async { Renderer::new_offscreen(&instance, 320, 240).await.ok() })
    else {
        burysu_gpu::no_adapter("shadow");
        return;
    };

    let mut doc = Document::default();
    doc.dispatch(Command::AddObject {
        name: "terrain".into(),
        kind: ObjectKind::Terrain {
            source: TerrainSource::Procedural(NoiseParams::default()),
            size: 128,
            height_scale: 0.55,
            material: String::new(),
            strata: None,
            erosion: None,
            vegetation: None,
            thermal_passes: 0,
            hydraulic_passes: 0,
            paint: Vec::new(),
        },
        transform: Transform::default(),
    })
    .unwrap();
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

    let home = OrbitCamera::default();
    let mut elsewhere = OrbitCamera::default();
    elsewhere.rotate(1.4, 0.2);

    let first = pollster::block_on(renderer.render_offscreen(&home, 0.0, false)).unwrap();
    let _ = pollster::block_on(renderer.render_offscreen(&elsewhere, 0.4, false)).unwrap();
    let again = pollster::block_on(renderer.render_offscreen(&home, 0.8, false)).unwrap();
    assert_eq!(
        first, again,
        "the same view rendered differently after an orbit — the cached \
         shadow map did not survive the frames that did not redraw it"
    );

    // Moving the sun has to invalidate it. Sunset from the other side: the
    // occluder's shadow cannot land where it did.
    doc.dispatch(Command::SetSky {
        sky: burysu_core::Sky {
            sun_azimuth: 240.0,
            sun_elevation: 18.0,
            ..doc.scene.sky.clone()
        },
    })
    .unwrap();
    renderer.sync_scene(&doc.scene).unwrap();
    let moved = pollster::block_on(renderer.render_offscreen(&home, 0.8, false)).unwrap();
    assert_ne!(moved, again, "moving the sun left the shadow map stale");
}
