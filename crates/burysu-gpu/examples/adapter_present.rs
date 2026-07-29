//! Exits 0 if this machine can give us a GPU adapter, non-zero otherwise.
//! `scripts/check.sh` asks first, then requires the GPU suites to actually run
//! (`BURYSU_REQUIRE_GPU`) instead of letting them skip themselves green.

fn main() {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
    }));
    match adapter {
        Some(a) => println!("{}", a.get_info().name),
        None => std::process::exit(1),
    }
}
