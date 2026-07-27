//! Sky dome pixel checks: presets produce distinct, plausibly-colored skies.

use burysu_core::Scene;
use burysu_gpu::{OrbitCamera, Renderer};

fn render_sky(preset: &str) -> Option<Vec<u8>> {
    let _gpu = burysu_gpu::gpu_test_lock();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let mut renderer =
        pollster::block_on(async { Renderer::new_offscreen(&instance, 160, 120).await.ok() })?;
    let mut scene = Scene::default(); // no objects → pure sky
    scene.sky.preset = preset.into();
    renderer.sync_scene(&scene).unwrap();
    let camera = OrbitCamera::default();
    Some(pollster::block_on(renderer.render_offscreen(&camera, 0.0, false)).unwrap())
}

#[test]
fn sky_presets_differ_and_look_right() {
    let Some(day) = render_sky("clear-day") else {
        burysu_gpu::no_adapter("sky");
        return;
    };
    let dusk = render_sky("dusk").unwrap();
    assert_ne!(day, dusk, "presets rendered identically");

    // Top-center of a clear day is blue-dominant…
    let px = |img: &Vec<u8>, x: usize, y: usize| {
        let i = (y * 160 + x) * 4;
        (img[i], img[i + 1], img[i + 2])
    };
    let (r, _g, b) = px(&day, 80, 6);
    assert!(b > r, "day zenith not blue: ({r}, _, {b})");
    // …while a dusk horizon is warm (red-dominant).
    let (r, _g, b) = px(&dusk, 80, 114);
    assert!(r > b, "dusk horizon not warm: ({r}, _, {b})");
}
