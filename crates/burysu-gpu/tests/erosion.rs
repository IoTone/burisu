//! Validates the WGSL erosion filter against the burysu-core CPU reference
//! (FSD §7) — same contract as the noise kernels. Needs any Vulkan/Metal/DX
//! adapter; lavapipe is enough. Skips with a note when no adapter exists.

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
    seed: u32,
) -> Vec<f32> {
    let mut data = generate_raw(SIZE, params);
    erosion::apply(&mut data, SIZE, strata, filter, seed);
    data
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
    let gen = NoiseGen::new(&device, SIZE);

    let shape = ErosionShape::default();
    let uniform = ErosionFilter::uniform;
    let cases = [
        ("default", no_beds(), ErosionFilter::default()),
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
        ),
        // The two operators added after the filter: the bedding that shapes
        // the input, and the bias that decides which end of the hill it cuts.
        ("bedded", Strata::default(), ErosionFilter::default()),
        (
            "biased",
            no_beds(),
            ErosionFilter {
                altitude_bias: 0.85,
                ..ErosionFilter::default()
            },
        ),
        (
            "guarded",
            no_beds(),
            uniform(ErosionShape {
                flat_guard: 0.8,
                ..shape
            }),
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
        ),
        // The same three shapes with the middle band switched off, so the
        // weights still cover the hillside but a stretch of it carves nothing.
        ("one band off", no_beds(), {
            let mut p = spread();
            p.zones[burysu_core::MONTANE].on = false;
            p
        }),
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
        ),
        // Bedding under bands, since the band mask is read off the *bedded*
        // input and the two have to agree on which surface that is.
        ("banded and bedded", Strata::default(), spread()),
    ];

    for (name, strata, filter) in cases {
        for (kind, seed) in [(NoiseKind::Ridged, 0u32), (NoiseKind::Fbm, 7)] {
            let params = NoiseParams {
                kind,
                seed,
                octaves: 4,
                ..NoiseParams::default()
            };
            gen.generate(&device, &queue, &params);
            gen.erosion_filter(&device, &queue, &filter, &strata, seed);
            let gpu = pollster::block_on(gen.read_back(&device, &queue)).unwrap();
            let cpu = cpu_reference(&params, &strata, &filter, seed);
            check(name, kind, seed, "height", &gpu, &cpu);

            let gpu_ridge = pollster::block_on(gen.read_ridge(&device, &queue)).unwrap();
            let cpu_ridge =
                erosion::ridge_map(&generate_raw(SIZE, &params), SIZE, &strata, &filter, seed);
            check(name, kind, seed, "ridge", &gpu_ridge, &cpu_ridge);
        }
    }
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
    erosion::apply(&mut cpu, SIZE, &Strata::default(), &off, 0);
    check(
        "bedding alone",
        NoiseKind::Ridged,
        0,
        "height",
        &after,
        &cpu,
    );
}
