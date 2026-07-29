//! Validates the WGSL erosion filter against the burysu-core CPU reference
//! (FSD §7) — same contract as the noise kernels. Needs any Vulkan/Metal/DX
//! adapter; lavapipe is enough. Skips with a note when no adapter exists.

use burysu_core::{erosion, generate_raw, ErosionFilter, NoiseKind, NoiseParams};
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
fn cpu_reference(params: &NoiseParams, filter: &ErosionFilter, seed: u32) -> Vec<f32> {
    let mut data = generate_raw(SIZE, params);
    erosion::apply(&mut data, SIZE, filter, seed);
    data
}

#[test]
fn gpu_filter_matches_cpu_reference() {
    let Some((_gpu, device, queue)) = gpu_device() else {
        burysu_gpu::no_adapter("erosion");
        return;
    };
    let gen = NoiseGen::new(&device, SIZE);

    let cases = [
        ("default", ErosionFilter::default()),
        (
            "sharp",
            ErosionFilter {
                strength: 0.9,
                scale: 0.1,
                rounding: 0.0,
                detail: 3.0,
                gully_weight: 1.0,
                ..ErosionFilter::default()
            },
        ),
        (
            "soft",
            ErosionFilter {
                strength: 0.3,
                scale: 0.3,
                rounding: 0.5,
                detail: 0.7,
                gully_weight: 0.25,
                slope_onset: 1.5,
                ..ErosionFilter::default()
            },
        ),
    ];

    for (name, filter) in cases {
        for (kind, seed) in [(NoiseKind::Ridged, 0u32), (NoiseKind::Fbm, 7)] {
            let params = NoiseParams {
                kind,
                seed,
                octaves: 4,
                ..NoiseParams::default()
            };
            gen.generate(&device, &queue, &params);
            gen.erosion_filter(&device, &queue, &filter, seed);
            let gpu = pollster::block_on(gen.read_back(&device, &queue)).unwrap();
            let cpu = cpu_reference(&params, &filter, seed);
            check(name, kind, seed, "height", &gpu, &cpu);

            let gpu_ridge = pollster::block_on(gen.read_ridge(&device, &queue)).unwrap();
            let cpu_ridge = erosion::ridge_map(&generate_raw(SIZE, &params), SIZE, &filter, seed);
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
    gen.erosion_filter(
        &device,
        &queue,
        &ErosionFilter {
            strength: 0.0,
            ..ErosionFilter::default()
        },
        0,
    );
    let after = pollster::block_on(gen.read_back(&device, &queue)).unwrap();
    assert_eq!(before, after);
}
