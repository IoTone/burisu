//! Sky dome pixel checks: presets produce distinct, plausibly-colored skies.

use burysu_core::Scene;
use burysu_gpu::{OrbitCamera, Renderer};

fn render_sky(preset: &str) -> Option<Vec<u8>> {
    let _gpu = burysu_gpu::gpu_test_lock();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let mut renderer =
        pollster::block_on(async { Renderer::new_offscreen(&instance, 160, 120).await.ok() })?;
    let mut scene = Scene::default(); // no objects → pure sky
                                      // `with_preset`, not a bare rename. The sky is a physical atmosphere now,
                                      // so a preset's *sun elevation* is what makes it that time of day — the
                                      // colours are not chosen, they fall out of how much air the light has come
                                      // through. Setting only the name leaves the sun where it was and gives
                                      // four identical skies, which is what this test caught.
    scene.sky = scene.sky.with_preset(preset);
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
    // …while a dusk horizon is warm (red-dominant), because by then the light
    // has come through fifty times more air than at noon and the blue has been
    // scattered out of it long before it arrives.
    let (r, _g, b) = px(&dusk, 80, 114);
    assert!(r > b, "dusk horizon not warm: ({r}, _, {b})");

    // (Dusk is warm at the horizon and still blue overhead — one model
    // producing both is what an authored gradient cannot do. Not asserted
    // here: where the zenith falls in the frame depends on the camera, and a
    // test that pins that is a test of the camera.)

    // Night is genuinely dark: the sun is below the horizon, so there is no
    // direct light at all and what is left is twilight.
    let night = render_sky("night").unwrap();
    let mean = |img: &[u8]| -> f64 {
        img.chunks_exact(4)
            .map(|p| p[0] as f64 + p[1] as f64 + p[2] as f64)
            .sum::<f64>()
            / (img.len() as f64 * 0.75)
    };
    assert!(
        mean(&night) < mean(&day) * 0.5,
        "night is not dark: {:.1} against a day of {:.1}",
        mean(&night),
        mean(&day)
    );
}
