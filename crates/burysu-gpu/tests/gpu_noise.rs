//! Validates the WGSL noise kernels against the burysu-core CPU reference
//! (FSD §7). Needs any Vulkan/Metal/DX adapter — lavapipe (CPU) is enough,
//! which is what CI installs. Skips with a note when no adapter exists.

use burysu_core::{generate_raw, NoiseKind, NoiseParams};
use burysu_gpu::NoiseGen;

const SIZE: u32 = 256;
/// The kernels mirror the CPU ops one-for-one, but drivers may fuse
/// multiply-adds; allow a small absolute tolerance on [0, ~2] values.
const TOLERANCE: f32 = 2e-4;

fn gpu_device() -> Option<(wgpu::Device, wgpu::Queue)> {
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
            required_limits: wgpu::Limits::downlevel_defaults(),
            memory_hints: wgpu::MemoryHints::default(),
        },
        None,
    ))
    .ok()
}

#[test]
fn gpu_matches_cpu_reference() {
    let Some((device, queue)) = gpu_device() else {
        eprintln!("gpu_noise: no GPU adapter available, skipping");
        return;
    };
    let mut gen = NoiseGen::new(&device, SIZE);

    for kind in [NoiseKind::Fbm, NoiseKind::Ridged, NoiseKind::Billow] {
        for seed in [0u32, 7] {
            let params = NoiseParams {
                kind,
                seed,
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
                "{kind:?} seed {seed}: GPU/CPU max abs diff {max_err} > {TOLERANCE}"
            );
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
fn gpu_minmax_reduction_matches_cpu() {
    let Some((device, queue)) = gpu_device() else {
        eprintln!("gpu_noise: no GPU adapter available, skipping");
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
