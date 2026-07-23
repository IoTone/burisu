//! Renders one real frame offscreen and asserts there are actual terrain
//! pixels in it — the test the M1 blank-canvas bug taught us to have.
//! (It still can't catch browser-only failures like Dawn-strict WGSL, but it
//! pins the whole native render path down to bytes.)

use burysu_gpu::{OrbitCamera, Renderer};

#[test]
fn offscreen_frame_contains_terrain() {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(renderer) =
        pollster::block_on(async { Renderer::new_offscreen(&instance, 320, 240).await.ok() })
    else {
        eprintln!("render_offscreen: no GPU adapter available, skipping");
        return;
    };
    let mut renderer = renderer;

    let camera = OrbitCamera::default();
    let pixels = pollster::block_on(renderer.render_offscreen(&camera, 0.0, false)).unwrap();
    assert_eq!(pixels.len(), 320 * 240 * 4);

    // Not a uniform frame (the blank-canvas failure mode)…
    let first = &pixels[..4];
    assert!(
        pixels.chunks_exact(4).any(|px| px != first),
        "frame is a single flat color: {first:?}"
    );
    // …and terrain actually covers part of it: count pixels that are not the
    // sky clear color (sRGB-encoded ~[190, 210, 228]).
    let non_sky = pixels
        .chunks_exact(4)
        .filter(|px| (px[0] as i32 - 190).abs() > 12 || (px[2] as i32 - 228).abs() > 12)
        .count();
    let share = non_sky as f32 / (320.0 * 240.0);
    assert!(
        share > 0.2,
        "terrain covers only {share:.2} of the frame (expected > 0.2)"
    );

    // Wireframe mode draws too, and differs from fill.
    let wire = pollster::block_on(renderer.render_offscreen(&camera, 0.0, true)).unwrap();
    assert_ne!(wire, pixels);
}
