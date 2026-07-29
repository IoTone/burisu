//! Validates the WGSL noise kernels against the burysu-core CPU reference
//! (FSD §7). Needs any Vulkan/Metal/DX adapter — lavapipe (CPU) is enough,
//! which is what CI installs. Skips with a note when no adapter exists.

use burysu_core::{
    erode_reference, generate_raw, ErosionKind, LandShape, Landform, NoiseKind, NoiseParams,
};
use burysu_gpu::NoiseGen;

const SIZE: u32 = 256;
/// The kernels mirror the CPU ops one-for-one, but drivers may fuse
/// multiply-adds; allow a small absolute tolerance on [0, ~2] values.
const TOLERANCE: f32 = 2e-4;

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
    eprintln!("gpu_noise: using adapter {:?}", adapter.get_info().name);
    pollster::block_on(adapter.request_device(
        &wgpu::DeviceDescriptor {
            label: Some("gpu_noise test"),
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

#[test]
fn gpu_matches_cpu_reference() {
    let Some((_gpu, device, queue)) = gpu_device() else {
        burysu_gpu::no_adapter("gpu_noise");
        return;
    };
    let mut gen = NoiseGen::new(&device, SIZE);

    for kind in [NoiseKind::Fbm, NoiseKind::Ridged, NoiseKind::Billow] {
        for seed in [0u32, 7] {
            // Every structural shape, and the domain warp, on both sides. The
            // shape is a second non-fractal layer over the generator, so it is
            // a second chance for the two implementations to disagree.
            for shape in LandShape::ALL {
                let params = NoiseParams {
                    kind,
                    seed,
                    landform: Landform {
                        shape,
                        amount: 0.8,
                        radius: 0.65,
                        warp: 0.4,
                    },
                    ..NoiseParams::default()
                };
                gen.generate(&device, &queue, &params);
                let gpu = pollster::block_on(gen.read_back(&device, &queue)).unwrap();
                let cpu = generate_raw(SIZE, &params);
                assert_eq!(gpu.len(), cpu.len());

                let mut max_err = 0.0f32;
                for (g, c) in gpu.iter().zip(&cpu) {
                    max_err = max_err.max((g - c).abs());
                }
                assert!(
                    max_err <= TOLERANCE,
                    "{kind:?} seed {seed} {shape:?}: GPU/CPU max abs diff {max_err} > {TOLERANCE}"
                );
            }
        }
    }

    // Diamond-square goes through the CPU + upload path; round-trip it too.
    let params = NoiseParams {
        kind: NoiseKind::DiamondSquare,
        ..NoiseParams::default()
    };
    gen.generate(&device, &queue, &params);
    let gpu = pollster::block_on(gen.read_back(&device, &queue)).unwrap();
    assert_eq!(gpu, generate_raw(SIZE, &params));

    // Resize invalidates and regenerates cleanly.
    gen.resize(&device, 128);
    gen.generate(&device, &queue, &NoiseParams::default());
    let small = pollster::block_on(gen.read_back(&device, &queue)).unwrap();
    assert_eq!(small.len(), 128 * 128);
}

#[test]
fn gpu_erosion_matches_cpu_reference() {
    let Some((_gpu, device, queue)) = gpu_device() else {
        burysu_gpu::no_adapter("gpu_noise");
        return;
    };
    let gen = NoiseGen::new(&device, 128);
    let params = NoiseParams::default();

    for (kind, passes) in [(ErosionKind::Thermal, 15), (ErosionKind::Hydraulic, 14)] {
        gen.generate(&device, &queue, &params);
        let mut cpu = pollster::block_on(gen.read_back(&device, &queue)).unwrap();
        erode_reference(&mut cpu, 128, kind, passes);

        gen.erode(&device, &queue, kind, passes);
        let gpu = pollster::block_on(gen.read_back(&device, &queue)).unwrap();

        let max_err = gpu
            .iter()
            .zip(&cpu)
            .map(|(g, c)| (g - c).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_err <= 5e-4,
            "{kind:?} x{passes}: GPU/CPU max abs diff {max_err}"
        );
    }
}

#[test]
fn gpu_ground_paint_raises_under_the_stroke() {
    let Some((_gpu, device, queue)) = gpu_device() else {
        burysu_gpu::no_adapter("gpu_noise");
        return;
    };
    let mut gen = NoiseGen::new(&device, 128);
    gen.generate(&device, &queue, &NoiseParams::default());
    let before = pollster::block_on(gen.read_back(&device, &queue)).unwrap();
    let masks = burysu_core::paint::rasterize(&[burysu_core::Stroke {
        target: burysu_core::PaintTarget::Ground,
        brush: burysu_core::Brush {
            radius: 0.1,
            hardness: 0.4,
            flow: 1.0,
        },
        points: vec![[0.5, 0.5]],
    }]);
    gen.upload_paint(&queue, &masks);
    gen.paint_ground(&device, &queue);
    let after = pollster::block_on(gen.read_back(&device, &queue)).unwrap();
    let center = 64 * 128 + 64;
    let corner = 2 * 128 + 2;
    assert!(
        after[center] > before[center],
        "the ground under the stroke did not rise: {} → {}",
        before[center],
        after[center]
    );
    assert!(
        (after[corner] - before[corner]).abs() < 1e-6,
        "a corner nobody painted moved"
    );
}

#[test]
fn gpu_minmax_reduction_matches_cpu() {
    let Some((_gpu, device, queue)) = gpu_device() else {
        burysu_gpu::no_adapter("gpu_noise");
        return;
    };
    let gen = NoiseGen::new(&device, SIZE);
    let params = NoiseParams::default();
    gen.generate(&device, &queue, &params);

    // Read back the reduced (min, max) pair.
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("minmax staging"),
        size: 8,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder =
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    encoder.copy_buffer_to_buffer(gen.minmax_buf(), 0, &staging, 0, 8);
    queue.submit(Some(encoder.finish()));
    let slice = staging.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::Maintain::Wait);
    let gpu_pair: [f32; 2] = *bytemuck::from_bytes(&slice.get_mapped_range());

    let cpu = generate_raw(SIZE, &params);
    let cpu_min = cpu.iter().copied().fold(f32::MAX, f32::min);
    let cpu_max = cpu.iter().copied().fold(f32::MIN, f32::max);
    assert!(
        (gpu_pair[0] - cpu_min).abs() <= TOLERANCE && (gpu_pair[1] - cpu_max).abs() <= TOLERANCE,
        "GPU (min,max) = {gpu_pair:?}, CPU = ({cpu_min}, {cpu_max})"
    );
}
