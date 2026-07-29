//! Renders one real frame offscreen and asserts there are actual terrain
//! pixels in it — the test the M1 blank-canvas bug taught us to have.
//! (It still can't catch browser-only failures like Dawn-strict WGSL, but it
//! pins the whole native render path down to bytes.)

use burysu_gpu::{OrbitCamera, Renderer};

/// The filter with one sediment opacity in every band — how a single global
/// `sediment` setting behaved before deposition became regional.
fn sedimented(sediment: f32) -> burysu_core::ErosionFilter {
    let mut f = burysu_core::ErosionFilter::default();
    f.set_all(|s| s.sediment = sediment);
    f
}

#[test]
fn offscreen_frame_contains_terrain() {
    let _gpu = burysu_gpu::gpu_test_lock();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(renderer) =
        pollster::block_on(async { Renderer::new_offscreen(&instance, 320, 240).await.ok() })
    else {
        burysu_gpu::no_adapter("render_offscreen");
        return;
    };
    let mut renderer = renderer;

    use burysu_core::{Command, Document, NoiseParams, ObjectKind, TerrainSource, Transform};
    let camera = OrbitCamera::default();

    // The scene is stated rather than inherited from the renderer's boot
    // state, so the empty frame below is the *same* scene with the terrain
    // taken out and nothing else different.
    let mut doc = Document::default();
    doc.dispatch(Command::AddObject {
        name: "terrain".into(),
        kind: ObjectKind::Terrain {
            source: TerrainSource::Procedural(NoiseParams::default()),
            size: 256,
            height_scale: 0.55,
            material: "verdant".into(),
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
    let pixels = pollster::block_on(renderer.render_offscreen(&camera, 0.0, false)).unwrap();
    assert_eq!(pixels.len(), 320 * 240 * 4);

    // Not a uniform frame (the blank-canvas failure mode)…
    let first = &pixels[..4];
    assert!(
        pixels.chunks_exact(4).any(|px| px != first),
        "frame is a single flat color: {first:?}"
    );

    // …and terrain actually covers part of it.
    //
    // Measured against a frame of the *same scene with the terrain removed*,
    // rather than against a hardcoded sky colour. The colour version counted
    // pixels far from sRGB [190, ·, 228] and read those as terrain, which was
    // true while the sky was a flat clear colour and stopped being true the
    // day it became an atmosphere: a gradient sky is nowhere near its own
    // midpoint at the top of the frame, so the sky counted as terrain and **an
    // empty scene passed at a share of 1.00 against a 0.2 threshold**. Both of
    // this test's failure modes passed on a frame with nothing in it — and the
    // test file was never edited, so nothing in the diff pointed at it.
    //
    // Diffing against the empty frame cannot rot that way: it assumes nothing
    // about what the sky looks like, only that terrain changes it.
    let empty = Document::default();
    renderer.sync_scene(&empty.scene).unwrap();
    let sky_only = pollster::block_on(renderer.render_offscreen(&camera, 0.0, false)).unwrap();
    let covered = pixels
        .chunks_exact(4)
        .zip(sky_only.chunks_exact(4))
        .filter(|(a, b)| (0..3).any(|i| (a[i] as i32 - b[i] as i32).abs() > 8))
        .count();
    let share = covered as f32 / (320.0 * 240.0);
    assert!(
        share > 0.2,
        "terrain covers only {share:.2} of the frame (expected > 0.2)"
    );
    renderer.sync_scene(&doc.scene).unwrap();

    // Wireframe mode draws too, and differs from fill.
    let wire = pollster::block_on(renderer.render_offscreen(&camera, 0.0, true)).unwrap();
    assert_ne!(wire, pixels);
}

#[test]
fn scene_mirror_renders_objects() {
    use burysu_core::{Command, Document, NoiseParams, ObjectKind, TerrainSource, Transform};

    let _gpu = burysu_gpu::gpu_test_lock();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(renderer) =
        pollster::block_on(async { Renderer::new_offscreen(&instance, 320, 240).await.ok() })
    else {
        burysu_gpu::no_adapter("render_offscreen");
        return;
    };
    let mut renderer = renderer;
    let camera = OrbitCamera::default();

    let mut doc = Document::default();
    let add = |doc: &mut Document, name: &str, kind: ObjectKind, y: f32| {
        doc.dispatch(Command::AddObject {
            name: name.into(),
            kind,
            transform: Transform {
                translation: [0.0, y, 0.0],
                ..Transform::default()
            },
        })
        .unwrap();
    };
    add(
        &mut doc,
        "terrain",
        ObjectKind::Terrain {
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
        0.0,
    );
    renderer.sync_scene(&doc.scene).unwrap();
    let terrain_only = pollster::block_on(renderer.render_offscreen(&camera, 0.0, false)).unwrap();

    add(&mut doc, "cube", ObjectKind::Cube, 0.8);
    add(&mut doc, "water", ObjectKind::water(0.35), 0.0);
    renderer.sync_scene(&doc.scene).unwrap();
    let with_objects = pollster::block_on(renderer.render_offscreen(&camera, 0.0, false)).unwrap();
    assert_ne!(
        with_objects, terrain_only,
        "cube + water changed no pixels — scene mirror is not drawing"
    );

    // Hiding the terrain removes it from the frame entirely.
    let terrain_id = doc.scene.objects[0].id;
    doc.dispatch(Command::SetHidden {
        id: terrain_id,
        hidden: true,
    })
    .unwrap();
    renderer.sync_scene(&doc.scene).unwrap();
    let hidden = pollster::block_on(renderer.render_offscreen(&camera, 0.0, false)).unwrap();
    assert_ne!(hidden, with_objects);
}

/// The sediment overlay and the simulated-erosion amounts are both driven
/// from the document through channels that are easy to break silently: the
/// sediment opacity rides in the environment texture, which a per-frame write
/// also touches (it did overwrite it once — see `write_environment`), and the
/// passes are re-derived rather than accumulated. Both are invisible to the
/// CPU-side unit tests, so they are pinned here, in rendered pixels.
#[test]
fn sediment_and_erosion_amounts_reach_the_frame() {
    use burysu_core::{Command, Document, NoiseParams, ObjectKind, TerrainSource, Transform};

    let _gpu = burysu_gpu::gpu_test_lock();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(mut renderer) =
        pollster::block_on(async { Renderer::new_offscreen(&instance, 320, 240).await.ok() })
    else {
        burysu_gpu::no_adapter("render_offscreen");
        return;
    };
    let camera = OrbitCamera::default();

    let mut doc = Document::default();
    let terrain = |sediment: f32, thermal: u32, hydraulic: u32| ObjectKind::Terrain {
        source: TerrainSource::Procedural(NoiseParams::default()),
        size: 128,
        height_scale: 0.55,
        material: String::new(),
        strata: None,
        erosion: Some(sedimented(sediment)),
        vegetation: None,
        thermal_passes: thermal,
        hydraulic_passes: hydraulic,
        paint: Vec::new(),
    };
    doc.dispatch(Command::AddObject {
        name: "terrain".into(),
        kind: terrain(0.0, 0, 0),
        transform: Transform::default(),
    })
    .unwrap();
    let id = doc.scene.objects[0].id;
    let render = |renderer: &mut Renderer, doc: &Document| {
        renderer.sync_scene(&doc.scene).unwrap();
        pollster::block_on(renderer.render_offscreen(&camera, 0.0, false)).unwrap()
    };
    let plain = render(&mut renderer, &doc);

    // Sediment at full opacity must be visible, not just stored.
    doc.dispatch(Command::SetKind {
        id,
        kind: terrain(1.0, 0, 0),
    })
    .unwrap();
    let sedimented = render(&mut renderer, &doc);
    assert_ne!(
        sedimented, plain,
        "sediment opacity changed no pixels — it is not reaching the material"
    );

    // Passes are an amount: dialling them up and back down returns the same
    // terrain, rather than compounding on the eroded result.
    doc.dispatch(Command::SetKind {
        id,
        kind: terrain(0.0, 40, 20),
    })
    .unwrap();
    let eroded = render(&mut renderer, &doc);
    assert_ne!(eroded, plain, "simulated erosion passes changed no pixels");

    doc.dispatch(Command::SetKind {
        id,
        kind: terrain(0.0, 0, 0),
    })
    .unwrap();
    assert_eq!(
        render(&mut renderer, &doc),
        plain,
        "returning the passes to zero did not restore the terrain"
    );
}

/// The erosion filter's three altitude bands have to survive the whole chain
/// — document, cache key, params buffer, kernel — and land in the frame. Two
/// distinct failure modes: a band's shape edit that never reaches the GPU
/// (nothing moves), and a band mask that is not really a mask (switching one
/// band off changes the ground the other two own).
#[test]
fn the_erosion_bands_reach_the_frame_separately() {
    use burysu_core::{
        Command, Document, ErosionFilter, ErosionShape, NoiseParams, ObjectKind, TerrainSource,
        Transform, SUMMIT, VALLEY,
    };

    let _gpu = burysu_gpu::gpu_test_lock();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(mut renderer) =
        pollster::block_on(async { Renderer::new_offscreen(&instance, 320, 240).await.ok() })
    else {
        burysu_gpu::no_adapter("render_offscreen");
        return;
    };
    let camera = OrbitCamera::default();
    let terrain = |erosion: ErosionFilter| ObjectKind::Terrain {
        source: TerrainSource::Procedural(NoiseParams::default()),
        size: 128,
        height_scale: 0.55,
        material: String::new(),
        strata: None,
        erosion: Some(erosion),
        vegetation: None,
        thermal_passes: 0,
        hydraulic_passes: 0,
        paint: Vec::new(),
    };
    let mut doc = Document::default();
    doc.dispatch(Command::AddObject {
        name: "terrain".into(),
        kind: terrain(ErosionFilter::default()),
        transform: Transform::default(),
    })
    .unwrap();
    let id = doc.scene.objects[0].id;
    let mut shot = |doc: &Document| {
        renderer.sync_scene(&doc.scene).unwrap();
        pollster::block_on(renderer.render_offscreen(&camera, 0.0, false)).unwrap()
    };
    let differ = |a: &[u8], b: &[u8]| a.chunks(4).zip(b.chunks(4)).filter(|(p, q)| p != q).count();

    let uniform = shot(&doc);

    // Retune one band hard. It has to move the picture.
    let mut split = ErosionFilter::default();
    split.zones[SUMMIT].shape = ErosionShape {
        strength: 1.6,
        slope_onset: 1.2,
        ..ErosionShape::default()
    };
    doc.dispatch(Command::SetKind {
        id,
        kind: terrain(split),
    })
    .unwrap();
    let alpine_cut = shot(&doc);
    let moved = differ(&uniform, &alpine_cut);
    assert!(
        moved > uniform.len() / 4 / 200,
        "retuning the alpine band moved only {moved} pixels"
    );

    // Now switch a *different* band off, from the same starting point. That
    // must move the picture too — and if the bands were secretly one control,
    // this would land on the identical frame as the edit above.
    let mut off = ErosionFilter::default();
    off.zones[VALLEY].on = false;
    doc.dispatch(Command::SetKind {
        id,
        kind: terrain(off),
    })
    .unwrap();
    let lowland_off = shot(&doc);
    assert!(
        differ(&uniform, &lowland_off) > uniform.len() / 4 / 200,
        "switching the lowland band off changed nothing"
    );
    assert!(
        differ(&alpine_cut, &lowland_off) > uniform.len() / 4 / 100,
        "two edits to different bands produced the same frame"
    );

    // All three off is the same picture as carving nothing. Run it with
    // bedding on, so the pass actually dispatches (the bedding operator shares
    // it) and the band loop has to skip all three inside the kernel rather
    // than being short-circuited on the host.
    let bedded = |erosion: ErosionFilter| {
        let mut kind = terrain(erosion);
        if let ObjectKind::Terrain { strata, .. } = &mut kind {
            *strata = Some(burysu_core::Strata::default());
        }
        kind
    };
    let mut all_off = ErosionFilter::default();
    for z in &mut all_off.zones {
        z.on = false;
    }
    doc.dispatch(Command::SetKind {
        id,
        kind: bedded(all_off),
    })
    .unwrap();
    let none = shot(&doc);
    doc.dispatch(Command::SetKind {
        id,
        kind: bedded(ErosionFilter::off()),
    })
    .unwrap();
    assert_eq!(
        differ(&none, &shot(&doc)),
        0,
        "three bands switched off is not the same as no carving"
    );
    // …and the bedding really was doing something, or the line above proves
    // nothing about the kernel.
    doc.dispatch(Command::SetKind {
        id,
        kind: terrain(ErosionFilter::off()),
    })
    .unwrap();
    assert!(
        differ(&none, &shot(&doc)) > 0,
        "the bedding that was supposed to keep the pass running did nothing"
    );
}

/// Turning the erosion strength down to zero has to take the sediment with
/// it. The ridge map lives in its own buffer and the filter kernel returns
/// early when there is nothing to carve, so the previous run's ridges used to
/// survive and the material kept painting alluvium down gullies that no
/// longer existed.
#[test]
fn zero_strength_erases_the_sediment_it_drew() {
    use burysu_core::{
        Command, Document, ErosionFilter, NoiseParams, ObjectKind, TerrainSource, Transform,
    };

    let _gpu = burysu_gpu::gpu_test_lock();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(mut renderer) =
        pollster::block_on(async { Renderer::new_offscreen(&instance, 320, 240).await.ok() })
    else {
        burysu_gpu::no_adapter("render_offscreen");
        return;
    };
    let camera = OrbitCamera::default();

    let terrain = |erosion: Option<ErosionFilter>| ObjectKind::Terrain {
        source: TerrainSource::Procedural(NoiseParams::default()),
        size: 128,
        height_scale: 0.55,
        material: String::new(),
        strata: None,
        erosion,
        vegetation: None,
        thermal_passes: 0,
        hydraulic_passes: 0,
        paint: Vec::new(),
    };
    let mut doc = Document::default();
    doc.dispatch(Command::AddObject {
        name: "terrain".into(),
        kind: terrain(None),
        transform: Transform::default(),
    })
    .unwrap();
    let id = doc.scene.objects[0].id;
    let render = |renderer: &mut Renderer, doc: &Document| {
        renderer.sync_scene(&doc.scene).unwrap();
        pollster::block_on(renderer.render_offscreen(&camera, 0.0, false)).unwrap()
    };
    let bare = render(&mut renderer, &doc);

    // Draw plenty of sediment...
    doc.dispatch(Command::SetKind {
        id,
        kind: terrain(Some(sedimented(1.0))),
    })
    .unwrap();
    assert_ne!(render(&mut renderer, &doc), bare);

    // ...then take the strength away. Sediment opacity is still 1: the point
    // is that there is nothing left for it to paint.
    doc.dispatch(Command::SetKind {
        id,
        kind: terrain(Some(ErosionFilter {
            // Sediment opacity is still 1 in every band: the point is that
            // there is nothing left for it to paint.
            zones: [burysu_core::ErosionZone {
                on: true,
                shape: burysu_core::ErosionShape {
                    strength: 0.0,
                    sediment: 1.0,
                    ..burysu_core::ErosionShape::default()
                },
            }; 3],
            ..ErosionFilter::default()
        })),
    })
    .unwrap();
    assert_eq!(
        render(&mut renderer, &doc),
        bare,
        "sediment survived the erosion that placed it"
    );
}

/// Water sits at `level x terrain height scale`, and the picker falls back to
/// the default scale when no terrain is visible. The renderer has to fall back
/// to the same one, or hiding a terrain draws water at one height and picks it
/// at another.
#[test]
fn hidden_terrain_does_not_move_the_water() {
    use burysu_core::{Command, Document, NoiseParams, ObjectKind, TerrainSource, Transform};

    let _gpu = burysu_gpu::gpu_test_lock();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(mut renderer) =
        pollster::block_on(async { Renderer::new_offscreen(&instance, 320, 240).await.ok() })
    else {
        burysu_gpu::no_adapter("render_offscreen");
        return;
    };
    let camera = OrbitCamera::default();
    let water = |doc: &mut Document| {
        doc.dispatch(Command::AddObject {
            name: "water".into(),
            kind: ObjectKind::water(0.4),
            transform: Transform::default(),
        })
        .unwrap();
    };
    let render = |renderer: &mut Renderer, doc: &Document| {
        renderer.sync_scene(&doc.scene).unwrap();
        pollster::block_on(renderer.render_offscreen(&camera, 0.0, false)).unwrap()
    };

    // A scene whose only terrain is hidden, and one with no terrain at all.
    let mut hidden = Document::default();
    hidden
        .dispatch(Command::AddObject {
            name: "terrain".into(),
            kind: ObjectKind::Terrain {
                source: TerrainSource::Procedural(NoiseParams::default()),
                size: 128,
                // Deliberately not the default: a stale value would show.
                height_scale: 1.1,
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
    let terrain_id = hidden.scene.objects[0].id;
    water(&mut hidden);
    // Render once visible, so a stale scale would have something to go stale from.
    let _ = render(&mut renderer, &hidden);
    hidden
        .dispatch(Command::SetHidden {
            id: terrain_id,
            hidden: true,
        })
        .unwrap();
    let with_hidden_terrain = render(&mut renderer, &hidden);

    let mut bare = Document::default();
    water(&mut bare);
    assert_eq!(
        with_hidden_terrain,
        render(&mut renderer, &bare),
        "a hidden terrain still moved the water"
    );
}

/// The pipeline works in linear light, so the sRGB transfer function must be
/// applied exactly once before display — never zero times, never twice.
/// Whether the hardware does it depends on the target format, and the engine
/// has two presentation paths with different ones.
///
/// Nothing fails when this is wrong; the picture is simply a gamma out, in
/// whichever direction the mismatch runs. And no test we own can see it,
/// because the tests, the readback presentation path and the Pi all render
/// offscreen, while the path that regressed is a desktop browser compositing
/// natively. Pinning the decision is the closest a native test gets to it.
#[test]
fn every_presentation_path_gamma_encodes_exactly_once() {
    use wgpu::TextureFormat as F;

    // The formats wgpu's WebGPU backend advertises for a canvas. None is sRGB
    // — `getPreferredCanvasFormat` is specified never to return one — so on
    // every browser path the shaders must encode.
    //
    // Note what this test deliberately does *not* assert: that we take an sRGB
    // view of the surface. That reads like the obvious fix and it validates on
    // every core device, but a view differing only in sRGB-ness requires
    // `core-features-and-limits`, and compatibility mode is defined as having
    // no features — so it fails on the Pi and nowhere we develop.
    for offered in [F::Rgba8Unorm, F::Bgra8Unorm] {
        assert!(
            burysu_gpu::shader_must_encode(offered),
            "{offered:?} does not gamma-encode on write, so the shader has to"
        );
    }
    for offered in [F::Rgba8UnormSrgb, F::Bgra8UnormSrgb] {
        assert!(
            !burysu_gpu::shader_must_encode(offered),
            "{offered:?} encodes in hardware; encoding again would double it"
        );
    }

    // And the offscreen path, which is what every other test in this file
    // renders through, encodes in hardware.
    let _gpu = burysu_gpu::gpu_test_lock();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(renderer) =
        pollster::block_on(async { Renderer::new_offscreen(&instance, 32, 32).await.ok() })
    else {
        burysu_gpu::no_adapter("render_offscreen");
        return;
    };
    assert!(renderer.color_format().is_srgb());
    assert!(!burysu_gpu::shader_must_encode(renderer.color_format()));
}

/// The heightmap and the display grid are independent resolutions, and the
/// vertex shader has to map between them. It used to do that with integer
/// division (`x * (hm - 1) / (n - 1)`), which truncates: on a map coarser than
/// the 256-vertex grid, neighbouring vertices landed on the *same* texel, so
/// the one-step difference the normal and the material slope are built from
/// came out exactly zero over most of the terrain. The landform was still
/// displaced correctly — it just reported itself as flat, so the material
/// painted it with the flattest layer and the lighting went matte.
///
/// The property that catches it: the same procedural landform sampled coarsely
/// and finely is the same landform. Fewer texels lose detail, they do not
/// change what the surface is made of or which way it faces.
#[test]
fn a_coarse_heightmap_renders_the_same_landform_as_a_fine_one() {
    use burysu_core::{Command, Document, NoiseParams, ObjectKind, TerrainSource, Transform};

    let _gpu = burysu_gpu::gpu_test_lock();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(mut renderer) =
        pollster::block_on(async { Renderer::new_offscreen(&instance, 320, 240).await.ok() })
    else {
        burysu_gpu::no_adapter("render_offscreen");
        return;
    };
    let camera = OrbitCamera::default();

    let frame_at = |renderer: &mut Renderer, size: u32| {
        let mut doc = Document::default();
        doc.dispatch(Command::AddObject {
            name: "terrain".into(),
            kind: ObjectKind::Terrain {
                source: TerrainSource::Procedural(NoiseParams::default()),
                size,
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
        pollster::block_on(renderer.render_offscreen(&camera, 0.0, false)).unwrap()
    };

    let coarse = frame_at(&mut renderer, 64);
    let fine = frame_at(&mut renderer, 256);

    let mean_delta = coarse
        .iter()
        .zip(&fine)
        .map(|(a, b)| (*a as i32 - *b as i32).unsigned_abs())
        .sum::<u32>() as f32
        / coarse.len() as f32
        / 255.0;
    assert!(
        mean_delta < 0.08,
        "a 64² and a 256² sampling of the same landform differ by {mean_delta:.3} \
         per channel — the coarse map is not being read as a surface"
    );

    // And the coarse frame is a landscape, not a flat wash: the material has
    // to still be choosing between layers somewhere.
    let spread = {
        let mut lo = 255u8;
        let mut hi = 0u8;
        for px in coarse.chunks_exact(4) {
            lo = lo.min(px[1]);
            hi = hi.max(px[1]);
        }
        hi - lo
    };
    assert!(spread > 60, "coarse frame green spans only {spread} levels");
}

/// Water is shaded against the terrain underneath it, not filled with a tint.
/// The properties that distinguish the two: raising the level has to change
/// the *colour* of water that was already there (it got deeper), and the
/// surface has to vary across itself (shallows, depths, surf) rather than
/// being one flat blue.
#[test]
fn water_reads_its_colour_from_the_terrain_beneath_it() {
    use burysu_core::{Command, Document, NoiseParams, ObjectKind, TerrainSource, Transform};

    let _gpu = burysu_gpu::gpu_test_lock();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(mut renderer) =
        pollster::block_on(async { Renderer::new_offscreen(&instance, 320, 240).await.ok() })
    else {
        burysu_gpu::no_adapter("render_offscreen");
        return;
    };
    // Low over the water, where a lake is most of the frame.
    let camera = OrbitCamera {
        pitch: 0.22,
        dist: 2.4,
        ..OrbitCamera::default()
    };

    let mut doc = Document::default();
    doc.dispatch(Command::AddObject {
        name: "terrain".into(),
        kind: ObjectKind::Terrain {
            source: TerrainSource::Procedural(NoiseParams::default()),
            size: 256,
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
    doc.dispatch(Command::AddObject {
        name: "water".into(),
        kind: ObjectKind::water(0.30),
        transform: Transform::default(),
    })
    .unwrap();
    let water_id = doc.scene.objects[1].id;

    let render = |r: &mut Renderer, doc: &Document| {
        r.sync_scene(&doc.scene).unwrap();
        pollster::block_on(r.render_offscreen(&camera, 1.0, false)).unwrap()
    };
    let shallow = render(&mut renderer, &doc);

    // Deepen it. Under a flat tint this moves the waterline and nothing else;
    // shaded against the bed, everything that was already wet gets darker too.
    doc.dispatch(Command::SetKind {
        id: water_id,
        kind: ObjectKind::water(0.42),
    })
    .unwrap();
    let deep = render(&mut renderer, &doc);

    // The sharp question is not how many pixels moved — the shoreline moving
    // would do that on its own — but whether water that was *already there*
    // changed colour. Under a flat tint it cannot; shaded against the bed it
    // must, because there is now more bed above it to look through.
    // Over the *map*, not over the whole frame. The sea runs to the horizon
    // (`scene::SEA_REACH`), and open ocean has no bed to be deeper over — it
    // cannot change when the level moves and must not, so counting it only
    // dilutes the thing being measured. The window is the map's own footprint,
    // projected: the four corners of the terrain at the waterline.
    let (x0, x1, y0, y1) = {
        let aspect = 320.0 / 240.0;
        let (mut lo_x, mut hi_x, mut lo_y, mut hi_y) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        for c in [
            [-1.0f32, 0.0, -1.0],
            [1.0, 0.0, -1.0],
            [-1.0, 0.0, 1.0],
            [1.0, 0.0, 1.0],
        ] {
            let ndc = camera.project(aspect, [c[0], 0.30 * 0.55, c[2]]);
            let (px, py) = ((ndc[0] * 0.5 + 0.5) * 320.0, (0.5 - ndc[1] * 0.5) * 240.0);
            lo_x = lo_x.min(px);
            hi_x = hi_x.max(px);
            lo_y = lo_y.min(py);
            hi_y = hi_y.max(py);
        }
        (
            lo_x.max(0.0) as usize,
            (hi_x.min(319.0) as usize).max(1),
            lo_y.max(0.0) as usize,
            (hi_y.min(239.0) as usize).max(1),
        )
    };
    let water_mean = |img: &[u8]| -> (f64, usize) {
        let mut sum = 0.0;
        let mut n = 0;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let px = &img[(y * 320 + x) * 4..];
                if px[2] as i32 > px[0] as i32 + 12 {
                    sum += px[2] as f64;
                    n += 1;
                }
            }
        }
        (sum / n.max(1) as f64, n)
    };
    let (bright, n_shallow) = water_mean(&shallow);
    let (dark, n_deep) = water_mean(&deep);
    assert!(
        n_shallow > 2000 && n_deep > 2000,
        "not enough water in frame to judge ({n_shallow}, {n_deep})"
    );
    // 8 levels, against 15.4 as shipped. The threshold was 3 while this
    // averaged the whole frame, and it very nearly caught nothing: with the sea
    // running to the horizon the same measurement reads 129.0 → 126.8, because
    // most of what it was averaging is open ocean with no bed under it and
    // therefore nothing to say about depth. Windowing to the map is what turned
    // a 2.2-level signal into a 15.4-level one.
    assert!(
        dark < bright - 8.0,
        "deepening the water did not darken it: {bright:.1} → {dark:.1}"
    );

    // And the surface is not one colour: count how many distinct blue levels
    // the water region spans.
    let mut seen = [false; 256];
    for px in deep.chunks_exact(4) {
        // Water is the blue-dominant part of the frame; terrain is not.
        if px[2] as i32 > px[0] as i32 + 12 {
            seen[px[2] as usize] = true;
        }
    }
    let levels = seen.iter().filter(|s| **s).count();
    assert!(
        levels > 40,
        "the water spans only {levels} blue levels — that is a flat fill"
    );

    // Deep water is opaque, exactly. Flood the map so nothing stands above the
    // surface, then move the bed: the frame must not change by one bit.
    //
    // This is the property that removes the rectangle. Everything that came
    // from below — the bed showing through, and the shadow the sun cast on the
    // *seabed*, whose caster runs to the map's square edge — had to stop
    // contributing before the sea got deep, or the shape of the terrain slab
    // is legible in the open ocean.
    doc.dispatch(Command::SetKind {
        id: water_id,
        kind: ObjectKind::water(1.0),
    })
    .unwrap();
    let flooded = render(&mut renderer, &doc);
    let terrain_id = doc.scene.objects[0].id;
    doc.dispatch(Command::SetKind {
        id: terrain_id,
        kind: ObjectKind::Terrain {
            source: TerrainSource::Procedural(NoiseParams {
                seed: 12345,
                octaves: 3,
                ..NoiseParams::default()
            }),
            size: 256,
            height_scale: 0.55,
            material: String::new(),
            strata: None,
            erosion: None,
            vegetation: None,
            thermal_passes: 0,
            hydraulic_passes: 0,
            paint: Vec::new(),
        },
    })
    .unwrap();
    let moved = render(&mut renderer, &doc);
    // Not bit-exact: the peaks come within `SEEN` of the surface, and those
    // shallows are *supposed* to follow the bed. Everything else must not.
    let changed = flooded
        .chunks_exact(4)
        .zip(moved.chunks_exact(4))
        .filter(|(a, b)| (0..3).any(|i| (a[i] as i32 - b[i] as i32).abs() > 2))
        .count();
    let share = changed as f32 / (320.0 * 240.0);
    assert!(
        share < 0.04,
        "moving the bed under deep water changed {:.1}% of the frame — the \
         seabed is showing through, as colour or as its own shadow, and either \
         way the map's rectangle is legible in the open sea",
        share * 100.0
    );
}

/// The scatter is placed by a compute pass and drawn with one
/// `drawIndexedIndirect` per species — the CPU never sees an instance, and so
/// cannot check one. What it can check is that turning the density up puts
/// plants in the frame, that turning it to zero takes them away again, and
/// that they land where the material paints ground rather than rock.
#[test]
fn vegetation_is_placed_and_drawn_without_a_readback() {
    use burysu_core::{
        Command, Document, NoiseParams, ObjectKind, TerrainSource, Transform, Vegetation,
    };

    let _gpu = burysu_gpu::gpu_test_lock();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(mut renderer) =
        pollster::block_on(async { Renderer::new_offscreen(&instance, 320, 240).await.ok() })
    else {
        burysu_gpu::no_adapter("render_offscreen");
        return;
    };
    let camera = OrbitCamera {
        pitch: 0.30,
        dist: 1.5,
        ..OrbitCamera::default()
    };

    let terrain = |vegetation: Option<Vegetation>| ObjectKind::Terrain {
        source: TerrainSource::Procedural(NoiseParams {
            octaves: 4,
            ..NoiseParams::default()
        }),
        size: 256,
        height_scale: 0.42,
        material: "verdant".into(),
        strata: None,
        erosion: None,
        vegetation,
        thermal_passes: 0,
        hydraulic_passes: 0,
        paint: Vec::new(),
    };

    let mut doc = Document::default();
    doc.dispatch(Command::AddObject {
        name: "terrain".into(),
        kind: terrain(None),
        transform: Transform::default(),
    })
    .unwrap();
    let id = doc.scene.objects[0].id;
    let render = |r: &mut Renderer, doc: &Document| {
        r.sync_scene(&doc.scene).unwrap();
        pollster::block_on(r.render_offscreen(&camera, 1.0, false)).unwrap()
    };
    let bare = render(&mut renderer, &doc);

    doc.dispatch(Command::SetKind {
        id,
        kind: terrain(Some(Vegetation {
            density: 1.0,
            scale: 2.0,
            ..Vegetation::default()
        })),
    })
    .unwrap();
    let grown = render(&mut renderer, &doc);

    // Plants are green and small, so count pixels that went *greener* — a
    // change alone could be anything, but a green shift on bare rock is a
    // plant standing in front of it.
    let greener = bare
        .chunks_exact(4)
        .zip(grown.chunks_exact(4))
        .filter(|(a, b)| {
            let d = |p: &[u8]| p[1] as i32 * 2 - p[0] as i32 - p[2] as i32;
            d(b) - d(a) > 10
        })
        .count();
    let share = greener as f32 / (320.0 * 240.0);
    assert!(
        share > 0.01,
        "vegetation covered {share:.4} of the frame — the placement pass \
         produced nothing, or the indirect draw drew nothing"
    );

    // Leaving the flats bare has to take plants away and leave the rest — the
    // slope band the scatter keeps is real ground, so the frame must land
    // strictly between "all of it" and "none of it".
    let greener_than_bare = |frame: &[u8]| {
        bare.chunks_exact(4)
            .zip(frame.chunks_exact(4))
            .filter(|(a, b)| {
                let d = |p: &[u8]| p[1] as i32 * 2 - p[0] as i32 - p[2] as i32;
                d(b) - d(a) > 10
            })
            .count()
    };
    doc.dispatch(Command::SetKind {
        id,
        kind: terrain(Some(Vegetation {
            density: 1.0,
            scale: 2.0,
            bare_flats: 1.0,
            ..Vegetation::default()
        })),
    })
    .unwrap();
    let on_slopes = greener_than_bare(&render(&mut renderer, &doc));
    assert!(
        on_slopes < greener * 3 / 4,
        "bare_flats at full took away nothing ({on_slopes} against {greener})"
    );
    assert!(
        on_slopes > 0,
        "bare_flats at full cleared the whole map — it is a floor on slope, \
         not an off switch"
    );

    // Density zero is off, exactly — not "nearly none".
    doc.dispatch(Command::SetKind {
        id,
        kind: terrain(Some(Vegetation {
            density: 0.0,
            scale: 1.0,
            ..Vegetation::default()
        })),
    })
    .unwrap();
    assert_eq!(
        render(&mut renderer, &doc),
        bare,
        "density 0 still drew something"
    );

    // And removing it entirely is the same picture as never having had it.
    doc.dispatch(Command::SetKind {
        id,
        kind: terrain(None),
    })
    .unwrap();
    assert_eq!(render(&mut renderer, &doc), bare);
}

/// The beach terrace plane's the strand flat against the waterline, and it
/// runs on the GPU inside the terrain chain — so the only way to see it is to
/// read the heights back.
///
/// Two properties, and the second is the one that matters. Adding water has to
/// change the ground near the waterline: a beach is a fact about the land, and
/// if the heightmap is identical then all the shader is doing is painting a
/// stripe on a hillside. And the ground it leaves has to be *flat* — the near
/// half of the strand is a surface the swash has planed level, not a slope
/// that happens to be sandy.
#[test]
fn water_planes_the_beach_flat() {
    use burysu_core::{Command, Document, NoiseParams, ObjectKind, TerrainSource, Transform};

    let _gpu = burysu_gpu::gpu_test_lock();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(mut renderer) =
        pollster::block_on(async { Renderer::new_offscreen(&instance, 64, 64).await.ok() })
    else {
        burysu_gpu::no_adapter("render_offscreen");
        return;
    };

    const N: u32 = 256;
    const LEVEL: f32 = 0.42;
    let mut doc = Document::default();
    doc.dispatch(Command::AddObject {
        name: "terrain".into(),
        kind: ObjectKind::Terrain {
            source: TerrainSource::Procedural(NoiseParams {
                octaves: 4,
                ..NoiseParams::default()
            }),
            size: N,
            height_scale: 0.55,
            material: "verdant".into(),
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

    let heights = |r: &mut Renderer, doc: &Document| -> Vec<f32> {
        r.sync_scene(&doc.scene).unwrap();
        let hm = pollster::block_on(r.export_heightmap()).unwrap();
        hm.data
    };
    let dry = heights(&mut renderer, &doc);

    doc.dispatch(Command::AddObject {
        name: "water".into(),
        kind: ObjectKind::water(LEVEL),
        transform: Transform::default(),
    })
    .unwrap();
    let wet = heights(&mut renderer, &doc);

    // Something moved, and only near the line: the terrace never touches
    // ground under the water or well above it.
    let moved = dry
        .iter()
        .zip(&wet)
        .filter(|(a, b)| (*a - *b).abs() > 1e-4)
        .count();
    assert!(
        moved > dry.len() / 400,
        "adding water moved {moved} of {} samples — the beach is paint, not ground",
        dry.len()
    );
    for (a, b) in dry.iter().zip(&wet) {
        if (a - b).abs() > 1e-4 {
            assert!(
                *a > LEVEL - 0.02 && *a < LEVEL + 0.12,
                "the terrace reached {a:.3} with the water at {LEVEL} — it is \
                 supposed to touch the strand and nothing else"
            );
            assert!(b < a, "the terrace raised ground; it only planes down");
        }
    }

    // Flat: walk rows and compare the local gradient on the strand against the
    // same terrain without water. The apron has to be markedly gentler.
    let grade = |h: &[f32]| {
        let (mut sum, mut n) = (0.0f64, 0usize);
        for y in 1..N - 1 {
            for x in 1..N - 1 {
                let i = (y * N + x) as usize;
                // The apron itself: the terrace compresses the seaward half
                // of the strand into a hand's breadth of height, so that is
                // where to look. The same height band on the dry terrain is a
                // thin slice of ordinary hillside.
                if h[i] < LEVEL + 0.0004 || h[i] > LEVEL + 0.0046 {
                    continue;
                }
                let dx = h[i + 1] - h[i - 1];
                let dy = h[i + N as usize] - h[i - N as usize];
                sum += (dx * dx + dy * dy).sqrt() as f64;
                n += 1;
            }
        }
        (sum / n.max(1) as f64, n)
    };
    let (rough, n_dry) = grade(&dry);
    let (planed, n_wet) = grade(&wet);
    assert!(
        n_dry > 60 && n_wet > 60,
        "not enough strand to judge ({n_dry}, {n_wet})"
    );
    assert!(
        planed < rough * 0.6,
        "the strand's gradient is {planed:.5} against {rough:.5} dry — that is \
         not a beach, it is a slope"
    );
}

/// A finer map has to reach the frame as finer *detail*, not just as different
/// noise. This is the property the display grid used to break.
///
/// The grid was fixed at 256 while the map went to 2048, so above 256² the
/// mesh — not the data — was the limit, on a product whose headline filter
/// carves gullies a few texels across. The Terrain Lab's own caption promises
/// that "512² carries finer branches than 256²"; it did not, much.
///
/// Measured as mean |Laplacian| of frame luminance, which is what "you can see
/// the gullies" reduces to. With the grid following the map, 512² reads about
/// a third busier than 256²; with the grid pinned at 256 it was a ninth. The
/// threshold sits between the two, so re-pinning the grid fails here rather
/// than passing quietly and looking slightly worse.
#[test]
fn a_finer_map_reaches_the_frame_as_finer_detail() {
    use burysu_core::{
        Command, Document, ErosionFilter, NoiseParams, ObjectKind, TerrainSource, Transform,
    };

    let _gpu = burysu_gpu::gpu_test_lock();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    const W: usize = 640;
    const H: usize = 480;
    let Some(mut renderer) = pollster::block_on(async {
        Renderer::new_offscreen(&instance, W as u32, H as u32)
            .await
            .ok()
    }) else {
        burysu_gpu::no_adapter("render_offscreen");
        return;
    };
    let camera = OrbitCamera::default();

    let frame_at = |renderer: &mut Renderer, size: u32| {
        let mut doc = Document::default();
        doc.dispatch(Command::AddObject {
            name: "terrain".into(),
            kind: ObjectKind::Terrain {
                source: TerrainSource::Procedural(NoiseParams::default()),
                size,
                height_scale: 0.55,
                material: String::new(),
                strata: None,
                // The filter is the point: it is what puts detail at the map's
                // own resolution instead of at the generator's.
                erosion: Some(ErosionFilter::default()),
                vegetation: None,
                thermal_passes: 0,
                hydraulic_passes: 0,
                paint: Vec::new(),
            },
            transform: Transform::default(),
        })
        .unwrap();
        renderer.sync_scene(&doc.scene).unwrap();
        pollster::block_on(renderer.render_offscreen(&camera, 0.0, false)).unwrap()
    };

    let detail = |px: &[u8]| {
        let lum = |i: usize| {
            let p = &px[i * 4..];
            0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32
        };
        let mut acc = 0.0f32;
        for y in 1..H - 1 {
            for x in 1..W - 1 {
                let i = y * W + x;
                acc += (4.0 * lum(i) - lum(i - 1) - lum(i + 1) - lum(i - W) - lum(i + W)).abs();
            }
        }
        acc / ((W - 2) * (H - 2)) as f32
    };

    // Held at one map size, against the grid — not a ratio between two map
    // sizes.
    //
    // The ratio version compared 512² against 256² and demanded 1.20. It was
    // adapter-sensitive in a way that mattered: on llvmpipe, which is the same
    // family as the rasterizer CI runs, the 256² baseline comes out less busy
    // than on a real GPU while the 512² figure does not move — so the ratio
    // inflates to 1.30 and **the test passed on CI with the exact regression it
    // was written to catch**. Measured by pinning `grid_for` back to 256: 1.18
    // on an RTX 2060 (correctly failing) against 1.30 on llvmpipe (wrongly
    // passing).
    //
    // Comparing one map at two grid resolutions removes the adapter's own
    // busyness from both sides of the comparison, because it is the same map.
    let fine = detail(&frame_at(&mut renderer, 512));
    renderer.grid_cap = Some(256);
    // The size has to change for the mesh to be rebuilt, so bounce off 256.
    let _ = frame_at(&mut renderer, 256);
    let capped = detail(&frame_at(&mut renderer, 512));
    renderer.grid_cap = None;
    assert!(
        fine > capped * 1.15,
        "a 512² map drawn on a 512 grid carries {fine:.2} of detail against \
         {capped:.2} on a 256 grid — the display grid is throwing away what the \
         finer map bought"
    );
}

/// A cliff dropping into the sea has no shallows to speak of, and the water
/// must not paint them anyway.
///
/// `SHALLOW` stands in for light coming back off the bottom. Where the ground
/// enters the water steeply there is barely any lit bottom to see: the face
/// takes the sun at grazing incidence, returns what little it does sideways
/// rather than up, and sees less sky because the cliff above is in the way.
/// Depth alone cannot tell the two apart — both shores have a fragment at
/// depth zero — so a depth-only shading paints the same teal fringe along a
/// fjord wall as along a sand shelf.
///
/// One scene, two shores, one frame. A wedge basin whose height depends only
/// on x, so both shorelines are straight, parallel, and reach the same seabed;
/// the only difference between them is how fast the ground gets there.
#[test]
fn steep_shores_get_no_shallow_water() {
    use burysu_core::{io, Command, Document, Heightmap, ObjectKind, TerrainSource, Transform};

    let _gpu = burysu_gpu::gpu_test_lock();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    const W: usize = 640;
    const H: usize = 480;
    let Some(mut renderer) = pollster::block_on(async {
        Renderer::new_offscreen(&instance, W as u32, H as u32)
            .await
            .ok()
    }) else {
        burysu_gpu::no_adapter("render_offscreen");
        return;
    };

    // Height as a function of x only. Gentle ramp on the left over a third of
    // the map, steep ramp on the right over a tenth of it; the flat seabed
    // between them means both shores bottom out at the same depth.
    const N: u32 = 256;
    let profile = |u: f32| -> f32 {
        if u < 0.10 {
            1.0
        } else if u < 0.42 {
            1.0 - (u - 0.10) / 0.32
        } else if u < 0.58 {
            0.0
        } else if u < 0.67 {
            (u - 0.58) / 0.09
        } else {
            1.0
        }
    };
    let data: Vec<f32> = (0..N * N)
        .map(|i| profile((i % N) as f32 / (N - 1) as f32))
        .collect();
    let png = Heightmap { size: N, data }.to_png16().expect("png");

    let mut doc = Document::default();
    doc.dispatch(Command::AddObject {
        name: "terrain".into(),
        kind: ObjectKind::Terrain {
            source: TerrainSource::ImportedPng {
                base64: io::base64_encode(&png),
            },
            size: N,
            // Chosen so the two shores land either side of the steepness
            // window rather than near its edges: the gentle ramp works out
            // around 0.06 and the steep one around 0.39, against edges at
            // 0.14 and 0.34.
            height_scale: 0.23,
            material: "verdant".into(),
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
    // Halfway up both ramps, so each shore reaches the seabed.
    doc.dispatch(Command::AddObject {
        name: "water".into(),
        kind: ObjectKind::water(0.5),
        transform: Transform::default(),
    })
    .unwrap();
    renderer.sync_scene(&doc.scene).unwrap();

    // Straight down, so image columns map monotonically to world x and the
    // frame's midline separates the two shores. 1.45 is the pitch clamp.
    let camera = OrbitCamera {
        yaw: 0.0,
        pitch: 1.45,
        dist: 2.2,
        target: [0.0, 0.0, 0.0].into(),
    };
    let px = pollster::block_on(renderer.render_offscreen(&camera, 0.0, false)).unwrap();

    // Brightest *column* of water, per half. Green because SHALLOW and DEEP
    // are three times apart in it — far more than either is in chroma.
    //
    // A column mean rather than a peak pixel: foam is a thin bright line along
    // the waterline and a peak would find it on both shores, which is exactly
    // the thing this test must not confuse with shallows. A column crossing
    // the shallows is mostly shallows; a column crossing the foam is mostly
    // not foam.
    let brightest = |x0: usize, x1: usize| {
        let mut best = 0.0f32;
        let mut water = 0usize;
        for x in x0..x1 {
            let mut sum = 0.0f32;
            let mut n = 0usize;
            // Middle 60% of rows: the offshore ramp widens the bed slope near
            // the map's edges, which would contaminate the sample.
            for y in (H * 2 / 10)..(H * 8 / 10) {
                let p = &px[(y * W + x) * 4..];
                // The same water mask the other water tests use. It also
                // excludes foam, whose blue barely leads its red.
                if (p[2] as i32) > (p[0] as i32) + 12 {
                    sum += p[1] as f32;
                    n += 1;
                }
            }
            water += n;
            if n > 40 {
                best = best.max(sum / n as f32);
            }
        }
        (best, water)
    };
    let (gentle, n_gentle) = brightest(0, W / 2);
    let (steep, n_steep) = brightest(W / 2, W);

    assert!(
        n_gentle > 3000 && n_steep > 3000,
        "not enough water to judge: {n_gentle} gentle, {n_steep} steep"
    );
    assert!(
        gentle > 100.0,
        "the gentle shore has no shallows at all ({gentle:.0}) — the shallow \
         term has been removed rather than gated"
    );
    assert!(
        gentle > steep + 40.0,
        "the cliff shore is as bright as the sand shelf ({steep:.0} against \
         {gentle:.0}) — the shallows are being painted on a wall"
    );
}

/// The relief brush has to change the ground you can *see*, which means it has
/// to run after the thing that draws it.
///
/// It used to run before the erosion filter, alongside the height brush. That
/// is right for height — a raised ridge should be weathered by everything below
/// it — and exactly wrong for relief, whose whole subject is the fine detail
/// the filter then regenerates. Softening the base and re-running the filter
/// put the detail straight back, so the brush appeared to do nothing.
#[test]
fn the_relief_brush_reaches_the_finished_ground() {
    use burysu_core::paint::{Brush, PaintTarget, Stroke};
    use burysu_core::{
        Command, Document, ErosionFilter, NoiseParams, ObjectKind, TerrainSource, Transform,
    };

    let _gpu = burysu_gpu::gpu_test_lock();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    const W: usize = 320;
    const H: usize = 240;
    let Some(mut renderer) = pollster::block_on(async {
        Renderer::new_offscreen(&instance, W as u32, H as u32)
            .await
            .ok()
    }) else {
        burysu_gpu::no_adapter("render_offscreen");
        return;
    };
    let camera = OrbitCamera::default();

    let scene = |paint: Vec<Stroke>| ObjectKind::Terrain {
        source: TerrainSource::Procedural(NoiseParams::default()),
        size: 256,
        height_scale: 0.55,
        material: "verdant".into(),
        strata: None,
        // The filter on, which is the case that matters: it is the thing that
        // was overwriting the brush.
        erosion: Some(ErosionFilter::default()),
        vegetation: None,
        thermal_passes: 0,
        hydraulic_passes: 0,
        paint,
    };

    let mut doc = Document::default();
    doc.dispatch(Command::AddObject {
        name: "terrain".into(),
        kind: scene(Vec::new()),
        transform: Transform::default(),
    })
    .unwrap();
    let id = doc.scene.objects[0].id;
    let frame = |r: &mut Renderer, d: &Document| {
        r.sync_scene(&d.scene).unwrap();
        pollster::block_on(r.render_offscreen(&camera, 0.0, false)).unwrap()
    };
    let plain = frame(&mut renderer, &doc);

    // A broad soften over the middle of the map.
    doc.dispatch(Command::SetKind {
        id,
        kind: scene(vec![Stroke {
            target: PaintTarget::Smooth,
            brush: Brush {
                radius: 0.45,
                hardness: 0.8,
                flow: 1.0,
            },
            points: vec![[0.5, 0.5]],
        }]),
    })
    .unwrap();
    let softened = frame(&mut renderer, &doc);

    // High-frequency energy in the middle of the frame, where the stroke is.
    // *Not* "did the frame change" — softening the base also changes the frame,
    // because the filter then cuts its gullies into different ground. What
    // distinguishes the two positions is whether the detail actually goes
    // away, so that is what this measures.
    let detail = |px: &[u8]| {
        let lum = |i: usize| {
            let p = &px[i * 4..];
            0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32
        };
        let mut acc = 0.0f32;
        let mut n = 0.0f32;
        for y in H / 3..H * 2 / 3 {
            for x in W / 3..W * 2 / 3 {
                let i = y * W + x;
                acc += (4.0 * lum(i) - lum(i - 1) - lum(i + 1) - lum(i - W) - lum(i + W)).abs();
                n += 1.0;
            }
        }
        acc / n
    };
    let (before, after) = (detail(&plain), detail(&softened));
    // 0.60 sits between the two behaviours this pins. As shipped the ratio is
    // 0.47; one pass running ahead of the filter — where relief used to sit —
    // measures 0.76, which is a real change and far too small to be a tool.
    assert!(
        after < before * 0.60,
        "a full-strength soften left {after:.2} of detail against {before:.2} — \
         either the brush is running before the filter, which puts the detail \
         straight back, or it is not running enough passes to be visible"
    );
}

/// The shore control widens the beach as *ground*, not only as paint.
///
/// The sand, the flat apron under it, the gullies kept out of it and the plants
/// kept off it are four passes reading one number, and the apron is the one
/// that can be measured without pixels: export the heights and see how far up
/// the shore the terrace reached.
///
/// Widening only the paint is the failure this guards against — sand painted
/// across a hillside is exactly the coloured contour line the terrace was
/// written to remove, and it gets *worse*, not better, as the band gets wider.
#[test]
fn a_wider_shore_planes_a_wider_strand() {
    use burysu_core::{Command, Document, NoiseParams, ObjectKind, TerrainSource, Transform};

    let _gpu = burysu_gpu::gpu_test_lock();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(mut renderer) =
        pollster::block_on(async { Renderer::new_offscreen(&instance, 64, 64).await.ok() })
    else {
        burysu_gpu::no_adapter("render_offscreen");
        return;
    };

    const N: u32 = 256;
    const LEVEL: f32 = 0.42;
    let mut doc = Document::default();
    doc.dispatch(Command::AddObject {
        name: "terrain".into(),
        kind: ObjectKind::Terrain {
            source: TerrainSource::Procedural(NoiseParams {
                octaves: 4,
                ..NoiseParams::default()
            }),
            size: N,
            height_scale: 0.55,
            material: "verdant".into(),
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
    doc.dispatch(Command::AddObject {
        name: "water".into(),
        kind: ObjectKind::WaterPlane {
            level: LEVEL,
            shore: 1.0,
        },
        transform: Transform::default(),
    })
    .unwrap();
    let water_id = doc.scene.objects[1].id;

    // The dry map, to measure the terrace against.
    let heights = |r: &mut Renderer, doc: &Document| -> Vec<f32> {
        r.sync_scene(&doc.scene).unwrap();
        pollster::block_on(r.export_heightmap()).unwrap().data
    };
    let narrow = heights(&mut renderer, &doc);

    doc.dispatch(Command::SetKind {
        id: water_id,
        kind: ObjectKind::WaterPlane {
            level: LEVEL,
            shore: 3.0,
        },
    })
    .unwrap();
    let wide = heights(&mut renderer, &doc);

    // How far above the waterline the terrace still moved ground. The apron is
    // measured on the *narrow* map's own heights so the two are compared over
    // the same terrain, not over their own results.
    let reach = |planed: &[f32]| {
        narrow
            .iter()
            .zip(planed)
            .filter(|(a, b)| (*a - *b).abs() > 1e-4)
            .fold(0.0f32, |m, (a, _)| m.max(a - LEVEL))
    };
    // At 1× the two maps are the same map, so measure that one against dry
    // ground: count how many texels each setting moved instead.
    let moved = |planed: &[f32]| {
        narrow
            .iter()
            .zip(planed)
            .filter(|(a, b)| (*a - *b).abs() > 1e-4)
            .count()
    };
    let widened = moved(&wide);
    assert!(
        widened > narrow.len() / 200,
        "tripling the shore moved {widened} of {} samples — the extra beach is \
         paint on a hillside, not ground",
        narrow.len()
    );
    // And it reached *up* the shore rather than merely re-planing what was
    // already flat: the widest displacement has to sit well above the band the
    // 1× terrace can touch at all (BEACH_FLAT * 2 = 0.08).
    // 0.15 sits between the two behaviours. As shipped the terrace reaches
    // 0.238 above the waterline at 3×; with the apron width left un-scaled and
    // only its lip following the setting it reaches 0.077, which is inside the
    // 0.08 band the 1× terrace already planes and is therefore no widening at
    // all.
    let up = reach(&wide);
    assert!(
        up > 0.15,
        "the widened terrace reached only {up:.3} above the waterline — the \
         default shore already planes to 0.08, so the extra beach is paint on a \
         hillside rather than ground"
    );
}

/// The sediment tone has to band on altitude *above the waterline* — the same
/// quantity the erosion filter bands on, and the same one the material's own
/// layers use.
///
/// It read the raw normalized height for as long as the filter did, and kept
/// reading it after the filter moved. On a scene with water the two then
/// disagree by the whole waterline: measured on the island preset — water at
/// 0.40, lines at 0.55/0.74 — the carving changes at a raw height of 0.73 while
/// the tone changed at 0.55. That is a second contour line halfway down the
/// hill, where the alluvium changes shade and nothing else changes at all.
///
/// The test puts the lines *below* the waterline, where the two readings differ
/// most starkly. Read as land altitude they sit on real ground and moving them
/// repaints it; read as raw height they are both underwater, every land
/// fragment is above them both, and the frame cannot change at all.
///
/// The filter is `uniform`, so all three regions carve identically and the
/// heightmap is byte-identical between the two frames. Only the tone can move.
#[test]
fn the_sediment_tone_bands_above_the_waterline() {
    use burysu_core::{
        Command, Document, ErosionFilter, ErosionShape, NoiseParams, ObjectKind, TerrainSource,
        Transform,
    };

    let _gpu = burysu_gpu::gpu_test_lock();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(mut renderer) =
        pollster::block_on(async { Renderer::new_offscreen(&instance, 200, 150).await.ok() })
    else {
        burysu_gpu::no_adapter("render_offscreen");
        return;
    };
    let camera = OrbitCamera::default();

    const LEVEL: f32 = 0.55;
    let filter = |treeline: f32| ErosionFilter {
        treeline,
        // Above the treeline and still under the water, so the summit region
        // owns everything the buggy reading would have painted.
        snowline: treeline + 0.02,
        ..ErosionFilter::uniform(ErosionShape {
            sediment: 1.0,
            ..ErosionShape::default()
        })
    };
    let terrain = |treeline: f32| ObjectKind::Terrain {
        source: TerrainSource::Procedural(NoiseParams {
            seed: 4,
            octaves: 4,
            ..NoiseParams::default()
        }),
        size: 256,
        height_scale: 0.55,
        material: "verdant".into(),
        strata: None,
        erosion: Some(filter(treeline)),
        vegetation: None,
        thermal_passes: 0,
        hydraulic_passes: 0,
        paint: Vec::new(),
    };

    let mut doc = Document::default();
    doc.dispatch(Command::AddObject {
        name: "terrain".into(),
        kind: terrain(0.20),
        transform: Transform::default(),
    })
    .unwrap();
    doc.dispatch(Command::AddObject {
        name: "water".into(),
        kind: ObjectKind::water(LEVEL),
        transform: Transform::default(),
    })
    .unwrap();
    let terrain_id = doc.scene.objects[0].id;

    let render = |r: &mut Renderer, doc: &Document| {
        r.sync_scene(&doc.scene).unwrap();
        pollster::block_on(r.render_offscreen(&camera, 0.0, false)).unwrap()
    };
    let low = render(&mut renderer, &doc);

    doc.dispatch(Command::SetKind {
        id: terrain_id,
        kind: terrain(0.44),
    })
    .unwrap();
    let high = render(&mut renderer, &doc);

    // Both lines are under the water. Read as raw height they change nothing;
    // read as land altitude they are 0.11 of the *whole* range apart, which is
    // a fifth of the land, and the alluvium there changes tone.
    let moved = low
        .chunks_exact(4)
        .zip(high.chunks_exact(4))
        .filter(|(a, b)| a[..3].iter().zip(&b[..3]).any(|(p, q)| p.abs_diff(*q) > 1))
        .count();
    assert!(
        moved > low.len() / 4 / 400,
        "moving the erosion lines under the waterline repainted {moved} pixels — \
         the sediment tone is banding on raw height, so the lines land in the \
         sea and the tone boundary sits at some unrelated contour on the hill"
    );
}

/// The sea has to end at the horizon, and nowhere nearer.
///
/// The water is a quad, and at six units across its far rim was inside the
/// frame: from any raised camera you saw a trapezoid of water with hard
/// diagonal corners, and above it the sky dome carried on downward — a flat
/// band of sky sitting *below* the true horizon, between the water's edge and
/// where the horizon actually is. Measured on a column of the island scene at
/// a low pitch, that band held one colour, exactly, for thirty rows and then
/// fell 64 levels into the sea. Nothing about the shading was wrong. There
/// simply was no more sea.
///
/// So the assertion is geometric rather than pictorial: find the row where the
/// frame steps from sky to water, and compare it with where a horizontal plane's
/// vanishing line actually falls under this projection. A plane that stops short
/// puts its edge *below* the vanishing line, by an angle that grows with the
/// camera's height — which is why raising the camera made it worse.
#[test]
fn the_sea_runs_to_the_horizon() {
    use burysu_core::{Command, Document, ObjectKind, Transform};

    let _gpu = burysu_gpu::gpu_test_lock();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    const W: usize = 320;
    const H: usize = 240;
    let Some(mut renderer) = pollster::block_on(async {
        Renderer::new_offscreen(&instance, W as u32, H as u32)
            .await
            .ok()
    }) else {
        burysu_gpu::no_adapter("render_offscreen");
        return;
    };
    // No terrain: nothing but sea and sky, so the only edge in the frame is the
    // one under test. Pitched down enough that the horizon is well inside the
    // frame and the camera is meaningfully above the surface — the defect
    // scales with exactly that height.
    let camera = OrbitCamera {
        pitch: 0.30,
        dist: 3.0,
        ..OrbitCamera::default()
    };
    let mut doc = Document::default();
    doc.dispatch(Command::AddObject {
        name: "water".into(),
        kind: ObjectKind::water(0.30),
        transform: Transform::default(),
    })
    .unwrap();
    renderer.sync_scene(&doc.scene).unwrap();
    let frame = pollster::block_on(renderer.render_offscreen(&camera, 0.0, false)).unwrap();

    // Where the vanishing line of a horizontal plane falls, in rows. Taken from
    // the camera itself rather than from a remembered number, so it follows any
    // later change to the field of view.
    let aspect = W as f32 / H as f32;
    let water_y = 0.30 * burysu_core::scene::DEFAULT_TERRAIN_HEIGHT_SCALE;
    let far = camera.project(aspect, [0.0, water_y, -1.0e7]);
    let horizon = (0.5 - far[1] * 0.5) * H as f32;
    assert!(
        (2.0..H as f32 - 2.0).contains(&horizon),
        "the horizon is not in frame at all ({horizon:.1})"
    );

    // The largest vertical step in a column well away from the sun's glint.
    let lum = |x: usize, y: usize| {
        let p = &frame[(y * W + x) * 4..];
        0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32
    };
    let column = W / 6;
    let (mut edge, mut best) = (0usize, 0.0f32);
    for y in 1..H {
        let step = (lum(column, y) - lum(column, y - 1)).abs();
        if step > best {
            best = step;
            edge = y;
        }
    }
    assert!(
        best > 12.0,
        "no sky/water edge found in the column at all (largest step {best:.1})"
    );
    // Eight rows, between the two behaviours. As shipped the steepest step lands
    // 3.6 rows below the vanishing line — the last rows of sea are hazed to
    // nearly the sky's own colour, so the sharpest change sits a little inside
    // the water rather than exactly on the line. With the plane six units across
    // it sat 26.6 rows low in this same frame, and further with every step the
    // camera rises.
    let off = edge as f32 - horizon;
    assert!(
        off.abs() < 8.0,
        "the sky/water edge is at row {edge} and the horizon is at {horizon:.1} \
         ({off:+.1} rows) — the sea stops short of the horizon and the sky is \
         being drawn below it"
    );
}
