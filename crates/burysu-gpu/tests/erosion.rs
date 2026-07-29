//! Validates the WGSL erosion filter against the burysu-core CPU reference
//! (FSD §7) — same contract as the noise kernels. Needs any Vulkan/Metal/DX
//! adapter; lavapipe is enough. Skips with a note when no adapter exists.

use burysu_core::paint::{self, Brush, Masks, PaintTarget, Stroke};
use burysu_core::{
    erosion, generate_raw, ErosionFilter, ErosionShape, ErosionZone, NoiseKind, NoiseParams, Strata,
};
use burysu_gpu::NoiseGen;

const SIZE: u32 = 256;
/// The filter chains ~5 octaves of transcendentals, so driver differences in
/// `exp`/`cos`/`sin` accumulate further than they do in the noise kernels.
/// Still tight enough that a structural mistake cannot hide under it.
const TOLERANCE: f32 = 3e-3;

/// The lock comes back with the device: it has to outlive it, or two
/// tests build devices concurrently and the driver falls over.
type Gpu = (
    std::sync::MutexGuard<'static, ()>,
    wgpu::Device,
    wgpu::Queue,
);

fn gpu_device() -> Option<Gpu> {
    let gpu = burysu_gpu::gpu_test_lock();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
    }))?;
    eprintln!("erosion: using adapter {:?}", adapter.get_info().name);
    pollster::block_on(adapter.request_device(
        &wgpu::DeviceDescriptor {
            label: Some("erosion test"),
            required_features: wgpu::Features::empty(),
            // The app's limits, so a kernel that would fail to create
            // its pipeline on the Pi fails here too.
            required_limits: burysu_gpu::compat_limits(),
            memory_hints: wgpu::MemoryHints::default(),
        },
        None,
    ))
    .ok()
    .map(|(device, queue)| (gpu, device, queue))
}

/// Same base map the GPU gets: generator output, normalized to [0,1].
fn cpu_reference(
    params: &NoiseParams,
    strata: &Strata,
    filter: &ErosionFilter,
    masks: &Masks,
    seed: u32,
) -> Vec<f32> {
    let mut data = generate_raw(SIZE, params);
    erosion::apply(&mut data, SIZE, strata, filter, masks, seed);
    data
}

/// A stroke on one band's mask, as a painted region the size of a valley.
fn band_stroke(band: usize, flow: f32, points: &[[f32; 2]]) -> Stroke {
    Stroke {
        target: PaintTarget::Zone(band as u8),
        brush: Brush {
            radius: 0.18,
            hardness: 0.35,
            flow,
        },
        points: points.to_vec(),
    }
}

fn no_beds() -> Strata {
    Strata {
        amount: 0.0,
        ..Strata::default()
    }
}

/// Three bands that share nothing a band is allowed to disagree about:
/// different depths, rounding, guards, spread, weighting and deposition. The
/// gully size is not among them — it is one setting for the whole map.
fn spread() -> ErosionFilter {
    let shapes = [
        ErosionShape {
            strength: 0.25,
            flat_guard: 1.3,
            gully_weight: 0.15,
            slope_onset: 1.4,
            sediment: 0.9,
        },
        ErosionShape::default(),
        ErosionShape {
            strength: 1.3,
            flat_guard: 0.0,
            slope_onset: 0.6,
            gully_weight: 0.95,
            sediment: 0.1,
        },
    ];
    ErosionFilter {
        // The shared half varied too, so a host struct that put `detail` or
        // `rounding` in the wrong slot shows up here.
        detail: 2.6,
        rounding: 0.35,
        zones: shapes.map(|shape| ErosionZone { on: true, shape }),
        ..ErosionFilter::default()
    }
}

#[test]
fn gpu_filter_matches_cpu_reference() {
    let Some((_gpu, device, queue)) = gpu_device() else {
        burysu_gpu::no_adapter("erosion");
        return;
    };
    let mut gen = NoiseGen::new(&device, SIZE);

    let shape = ErosionShape::default();
    let uniform = ErosionFilter::uniform;
    let cases: [(&str, Strata, ErosionFilter, Vec<Stroke>); 15] = [
        ("default", no_beds(), ErosionFilter::default(), vec![]),
        (
            "sharp",
            no_beds(),
            ErosionFilter {
                scale: 0.1,
                rounding: 0.0,
                detail: 3.0,
                ..uniform(ErosionShape {
                    strength: 0.9,
                    gully_weight: 1.0,
                    ..shape
                })
            },
            vec![],
        ),
        (
            "soft",
            no_beds(),
            ErosionFilter {
                scale: 0.3,
                rounding: 0.5,
                detail: 0.7,
                ..uniform(ErosionShape {
                    strength: 0.3,
                    gully_weight: 0.25,
                    slope_onset: 1.5,
                    ..shape
                })
            },
            vec![],
        ),
        // The two operators added after the filter: the bedding that shapes
        // the input, and the bias that decides which end of the hill it cuts.
        (
            "bedded",
            Strata::default(),
            ErosionFilter::default(),
            vec![],
        ),
        (
            "biased",
            no_beds(),
            ErosionFilter {
                altitude_bias: 0.85,
                ..ErosionFilter::default()
            },
            vec![],
        ),
        (
            "guarded",
            no_beds(),
            uniform(ErosionShape {
                flat_guard: 0.8,
                ..shape
            }),
            vec![],
        ),
        (
            "badlands",
            Strata {
                amount: 0.8,
                steps: 22.0,
                tilt: -0.6,
            },
            ErosionFilter {
                altitude_bias: -0.7,
                ..ErosionFilter::default()
            },
            vec![],
        ),
        // Three bands that disagree about everything a band can disagree
        // about, blended per texel — the case that catches a host struct
        // whose per-band fields landed in the wrong slot.
        (
            "banded",
            no_beds(),
            ErosionFilter {
                treeline: 0.42,
                snowline: 0.68,
                blend: 0.06,
                ..spread()
            },
            vec![],
        ),
        // The same three shapes with the middle band switched off, so the
        // weights still cover the hillside but a stretch of it carves nothing.
        (
            "one band off",
            no_beds(),
            {
                let mut p = spread();
                p.zones[burysu_core::MONTANE].on = false;
                p
            },
            vec![],
        ),
        // Degenerate lines: no montane band at all, and a crossfade wider than
        // the gap between the two lines.
        (
            "lines together",
            no_beds(),
            ErosionFilter {
                treeline: 0.5,
                snowline: 0.5,
                blend: 0.25,
                ..spread()
            },
            vec![],
        ),
        // Bedding under bands, since the band mask is read off the *bedded*
        // input and the two have to agree on which surface that is.
        ("banded and bedded", Strata::default(), spread(), vec![]),
        // --- painted band masks. These are the cases that catch the mask
        // riding in the tail of the parameter buffer: a stride, an offset or a
        // texel-centre convention that disagrees between the two sides shows up
        // here as a mask sampled somewhere else entirely.
        (
            "painted alpine over the lowlands",
            no_beds(),
            spread(),
            vec![band_stroke(
                burysu_core::ALPINE,
                1.0,
                &[[0.2, 0.3], [0.45, 0.55]],
            )],
        ),
        (
            "painted out",
            no_beds(),
            spread(),
            vec![
                band_stroke(burysu_core::LOWLAND, -1.0, &[[0.6, 0.4]]),
                band_stroke(burysu_core::MONTANE, -1.0, &[[0.6, 0.4]]),
                band_stroke(burysu_core::ALPINE, -1.0, &[[0.6, 0.4]]),
            ],
        ),
        (
            "two bands painted over each other",
            no_beds(),
            spread(),
            vec![
                band_stroke(burysu_core::LOWLAND, 0.8, &[[0.3, 0.7], [0.7, 0.7]]),
                band_stroke(burysu_core::ALPINE, 0.5, &[[0.5, 0.7]]),
            ],
        ),
        // A stroke that runs off the edge, since the rasterizer keeps such a
        // path and the two samplers have to clamp the same way.
        (
            "painted off the edge",
            no_beds(),
            spread(),
            vec![band_stroke(
                burysu_core::ALPINE,
                1.0,
                &[[-0.05, 0.5], [0.1, 0.5]],
            )],
        ),
    ];

    for (name, strata, filter, strokes) in cases {
        let masks = paint::rasterize(&strokes);
        for (kind, seed) in [(NoiseKind::Ridged, 0u32), (NoiseKind::Fbm, 7)] {
            let params = NoiseParams {
                kind,
                seed,
                octaves: 4,
                ..NoiseParams::default()
            };
            gen.generate(&device, &queue, &params);
            gen.upload_paint(&queue, &masks);
            gen.erosion_filter(&device, &queue, &filter, &strata, seed);
            let gpu = pollster::block_on(gen.read_back(&device, &queue)).unwrap();
            let cpu = cpu_reference(&params, &strata, &filter, &masks, seed);
            check(name, kind, seed, "height", &gpu, &cpu);

            let gpu_ridge = pollster::block_on(gen.read_ridge(&device, &queue)).unwrap();
            let cpu_ridge = erosion::ridge_map(
                &generate_raw(SIZE, &params),
                SIZE,
                &strata,
                &filter,
                &masks,
                seed,
            );
            check(name, kind, seed, "ridge", &gpu_ridge, &cpu_ridge);
        }
    }
}

/// The two ground channels, which do not go through the filter at all — they
/// are their own kernels over the raw heights, so they need their own parity.
#[test]
fn gpu_ground_paint_matches_cpu_reference() {
    let Some((_gpu, device, queue)) = gpu_device() else {
        burysu_gpu::no_adapter("erosion");
        return;
    };
    let mut gen = NoiseGen::new(&device, SIZE);
    let params = NoiseParams {
        octaves: 4,
        ..NoiseParams::default()
    };
    let dab = |target, flow, radius, points: &[[f32; 2]]| Stroke {
        target,
        brush: Brush {
            radius,
            hardness: 0.4,
            flow,
        },
        points: points.to_vec(),
    };
    let cases = [
        (
            "raise",
            vec![dab(
                PaintTarget::Ground,
                0.9,
                0.15,
                &[[0.3, 0.3], [0.6, 0.45]],
            )],
        ),
        (
            "carve",
            vec![dab(PaintTarget::Ground, -0.7, 0.2, &[[0.5, 0.5]])],
        ),
        (
            "raise and carve overlapping",
            vec![
                dab(PaintTarget::Ground, 0.8, 0.25, &[[0.4, 0.4]]),
                dab(PaintTarget::Ground, -0.5, 0.1, &[[0.45, 0.42]]),
            ],
        ),
        (
            "smooth",
            vec![dab(PaintTarget::Smooth, 1.0, 0.2, &[[0.5, 0.5]])],
        ),
        (
            "both channels",
            vec![
                dab(PaintTarget::Ground, 0.9, 0.2, &[[0.35, 0.65]]),
                dab(PaintTarget::Smooth, 0.8, 0.2, &[[0.35, 0.65]]),
            ],
        ),
        (
            "off the edge",
            vec![dab(PaintTarget::Ground, 1.0, 0.12, &[[0.98, 0.02]])],
        ),
    ];

    for (name, strokes) in cases {
        let masks = paint::rasterize(&strokes);
        gen.generate(&device, &queue, &params);
        let base = pollster::block_on(gen.read_back(&device, &queue)).unwrap();
        gen.upload_paint(&queue, &masks);
        if masks.has(0) {
            gen.paint_ground(&device, &queue);
        }
        if masks.has(1) {
            gen.paint_smooth(&device, &queue);
        }
        let gpu = pollster::block_on(gen.read_back(&device, &queue)).unwrap();

        // The CPU side works in the same raw units and scales by the same
        // pre-paint relief the kernel reads out of the reduction buffer.
        let mut cpu = base.clone();
        let span = base.iter().copied().fold(f32::MIN, f32::max)
            - base.iter().copied().fold(f32::MAX, f32::min);
        paint::apply_ground(&mut cpu, SIZE, &masks, span);
        paint::apply_smooth(&mut cpu, SIZE, &masks);
        check(name, NoiseKind::Ridged, 0, "paint", &gpu, &cpu);
        assert_ne!(base, gpu, "{name}: the paint did nothing");
    }
}

/// And an unpainted map has to come out of the chain untouched, so that every
/// scene made before this feature existed still renders as it did.
#[test]
fn an_unpainted_map_is_untouched_by_the_paint_path() {
    let Some((_gpu, device, queue)) = gpu_device() else {
        burysu_gpu::no_adapter("erosion");
        return;
    };
    let mut gen = NoiseGen::new(&device, SIZE);
    let params = NoiseParams::default();
    gen.generate(&device, &queue, &params);
    gen.upload_paint(&queue, &Masks::blank());
    gen.erosion_filter(&device, &queue, &ErosionFilter::default(), &no_beds(), 0);
    let with_blank = pollster::block_on(gen.read_back(&device, &queue)).unwrap();

    gen.generate(&device, &queue, &params);
    gen.erosion_filter(&device, &queue, &ErosionFilter::default(), &no_beds(), 0);
    let without = pollster::block_on(gen.read_back(&device, &queue)).unwrap();
    assert_eq!(with_blank, without);
}

fn check(name: &str, kind: NoiseKind, seed: u32, what: &str, gpu: &[f32], cpu: &[f32]) {
    assert_eq!(gpu.len(), cpu.len());
    let mut max_err = 0.0f32;
    let mut worst = 0usize;
    for (i, (g, c)) in gpu.iter().zip(cpu).enumerate() {
        if (g - c).abs() > max_err {
            max_err = (g - c).abs();
            worst = i;
        }
    }
    assert!(
        max_err <= TOLERANCE,
        "{name}/{kind:?} seed {seed} {what}: max abs diff {max_err} > {TOLERANCE} \
         at texel {worst} (gpu {}, cpu {})",
        gpu[worst],
        cpu[worst]
    );
}

#[test]
fn zero_strength_leaves_the_heightmap_alone() {
    let Some((_gpu, device, queue)) = gpu_device() else {
        burysu_gpu::no_adapter("erosion");
        return;
    };
    let gen = NoiseGen::new(&device, SIZE);
    let params = NoiseParams::default();
    gen.generate(&device, &queue, &params);
    let before = pollster::block_on(gen.read_back(&device, &queue)).unwrap();
    gen.erosion_filter(&device, &queue, &ErosionFilter::off(), &no_beds(), 0);
    let after = pollster::block_on(gen.read_back(&device, &queue)).unwrap();
    assert_eq!(before, after);
}

/// The bedding operator shares the filter's pass, so it has to run when the
/// filter itself is switched off — the two are separate controls and either
/// one alone is a reason to do the work.
#[test]
fn bedding_applies_without_any_erosion() {
    let Some((_gpu, device, queue)) = gpu_device() else {
        burysu_gpu::no_adapter("erosion");
        return;
    };
    let gen = NoiseGen::new(&device, SIZE);
    let params = NoiseParams::default();
    let off = ErosionFilter::off();
    gen.generate(&device, &queue, &params);
    let before = pollster::block_on(gen.read_back(&device, &queue)).unwrap();
    gen.erosion_filter(&device, &queue, &off, &Strata::default(), 0);
    let after = pollster::block_on(gen.read_back(&device, &queue)).unwrap();
    assert_ne!(before, after, "bedding did nothing without erosion");

    let mut cpu = generate_raw(SIZE, &params);
    erosion::apply(&mut cpu, SIZE, &Strata::default(), &off, &Masks::blank(), 0);
    check(
        "bedding alone",
        NoiseKind::Ridged,
        0,
        "height",
        &after,
        &cpu,
    );
}
