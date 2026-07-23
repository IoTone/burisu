//! GPU heightmap generation: the WGSL noise kernels plus the min/max
//! reduction that feeds normalization. Deliberately surface-free so native
//! tests can validate GPU output against the burysu-core CPU reference
//! without a window (FSD §7).

use burysu_core::{NoiseKind, NoiseParams};

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct NoiseUniforms {
    seed: u32,
    octaves: u32,
    size: u32,
    kind: u32,
    frequency: f32,
    lacunarity: f32,
    gain: f32,
    _pad: f32,
}

const NUM_GROUPS: u64 = 64;

pub struct NoiseGen {
    noise_pipeline: wgpu::ComputePipeline,
    reduce1: wgpu::ComputePipeline,
    reduce2: wgpu::ComputePipeline,
    bgl: wgpu::BindGroupLayout,
    params_buf: wgpu::Buffer,
    heights_buf: wgpu::Buffer,
    minmax_buf: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    size: u32,
}

impl NoiseGen {
    pub fn new(device: &wgpu::Device, size: u32) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("noise"),
            source: wgpu::ShaderSource::Wgsl(include_str!("noise.wgsl").into()),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("noise bgl"),
            entries: &[
                // Storage (not uniform) to dodge the V3D compute uniform-struct
                // misread — see the matching comment in noise.wgsl.
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("noise layout"),
            bind_group_layouts: &[&bgl],
            push_constant_ranges: &[],
        });
        let pipeline = |entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&layout),
                module: &shader,
                entry_point: Some(entry),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            })
        };
        let params_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("noise params"),
            size: std::mem::size_of::<NoiseUniforms>() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let (heights_buf, minmax_buf) = Self::data_buffers(device, size);
        let bind_group =
            Self::make_bind_group(device, &bgl, &params_buf, &heights_buf, &minmax_buf);
        Self {
            noise_pipeline: pipeline("noise_main"),
            reduce1: pipeline("reduce_pass1"),
            reduce2: pipeline("reduce_pass2"),
            bgl,
            params_buf,
            heights_buf,
            minmax_buf,
            bind_group,
            size,
        }
    }

    fn data_buffers(device: &wgpu::Device, size: u32) -> (wgpu::Buffer, wgpu::Buffer) {
        let heights = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("heights"),
            size: (size as u64 * size as u64) * 4,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let minmax = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("minmax"),
            size: NUM_GROUPS * 8,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        (heights, minmax)
    }

    fn make_bind_group(
        device: &wgpu::Device,
        bgl: &wgpu::BindGroupLayout,
        params: &wgpu::Buffer,
        heights: &wgpu::Buffer,
        minmax: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("noise bg"),
            layout: bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: heights.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: minmax.as_entire_binding(),
                },
            ],
        })
    }

    pub fn size(&self) -> u32 {
        self.size
    }

    /// Raw heights buffer (un-normalized), `size²` f32s.
    pub fn heights_buf(&self) -> &wgpu::Buffer {
        &self.heights_buf
    }

    /// After `generate`/`upload`, element 0 holds the global (min, max) pair.
    pub fn minmax_buf(&self) -> &wgpu::Buffer {
        &self.minmax_buf
    }

    pub fn resize(&mut self, device: &wgpu::Device, size: u32) {
        if size == self.size {
            return;
        }
        let (heights, minmax) = Self::data_buffers(device, size);
        self.bind_group =
            Self::make_bind_group(device, &self.bgl, &self.params_buf, &heights, &minmax);
        self.heights_buf = heights;
        self.minmax_buf = minmax;
        self.size = size;
    }

    /// Fill the heights buffer for the given params and reduce min/max.
    /// Spectral kinds run on the GPU; diamond-square is generated CPU-side
    /// (cheap, O(n²)) and uploaded — either way the buffers end up the same.
    pub fn generate(&self, device: &wgpu::Device, queue: &wgpu::Queue, params: &NoiseParams) {
        if params.kind == NoiseKind::DiamondSquare {
            let data = burysu_core::generate_raw(self.size, params);
            self.upload(device, queue, bytemuck::cast_slice(&data));
            return;
        }
        let kind = match params.kind {
            NoiseKind::Fbm => 0u32,
            NoiseKind::Ridged => 1,
            NoiseKind::Billow => 2,
            NoiseKind::DiamondSquare => unreachable!(),
        };
        queue.write_buffer(
            &self.params_buf,
            0,
            bytemuck::bytes_of(&NoiseUniforms {
                seed: params.seed,
                octaves: params.octaves,
                size: self.size,
                kind,
                frequency: params.frequency,
                lacunarity: params.lacunarity,
                gain: params.gain,
                _pad: 0.0,
            }),
        );
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("noise"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("noise pass"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_pipeline(&self.noise_pipeline);
            let groups = self.size.div_ceil(16);
            pass.dispatch_workgroups(groups, groups, 1);
            pass.set_pipeline(&self.reduce1);
            pass.dispatch_workgroups(NUM_GROUPS as u32, 1, 1);
            pass.set_pipeline(&self.reduce2);
            pass.dispatch_workgroups(1, 1, 1);
        }
        queue.submit(Some(encoder.finish()));
    }

    /// Upload CPU-produced raw heights (diamond-square, PNG import) and run
    /// the min/max reduction so normalization matches the GPU path.
    pub fn upload(&self, device: &wgpu::Device, queue: &wgpu::Queue, raw: &[u8]) {
        assert_eq!(raw.len() as u64, self.heights_buf.size());
        queue.write_buffer(&self.heights_buf, 0, raw);
        // The reduction only reads P.size; keep it current.
        queue.write_buffer(
            &self.params_buf,
            0,
            bytemuck::bytes_of(&NoiseUniforms {
                seed: 0,
                octaves: 0,
                size: self.size,
                kind: 0,
                frequency: 0.0,
                lacunarity: 0.0,
                gain: 0.0,
                _pad: 0.0,
            }),
        );
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("upload"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("reduce pass"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_pipeline(&self.reduce1);
            pass.dispatch_workgroups(NUM_GROUPS as u32, 1, 1);
            pass.set_pipeline(&self.reduce2);
            pass.dispatch_workgroups(1, 1, 1);
        }
        queue.submit(Some(encoder.finish()));
    }

    /// Resolves once all GPU work submitted so far has completed, via a tiny
    /// staging-buffer map (`Queue::on_submitted_work_done` is unimplemented
    /// in wgpu's browser backend — a map_async on a freshly copied buffer is
    /// the portable fence).
    pub fn fence(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> impl std::future::Future<Output = ()> + 'static {
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fence"),
            size: 8,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("fence"),
        });
        encoder.copy_buffer_to_buffer(&self.minmax_buf, 0, &staging, 0, 8);
        queue.submit(Some(encoder.finish()));
        let (tx, rx) = futures_channel::oneshot::channel::<()>();
        staging.slice(..).map_async(wgpu::MapMode::Read, move |_| {
            let _ = tx.send(());
        });
        #[cfg(not(target_arch = "wasm32"))]
        device.poll(wgpu::Maintain::Wait);
        async move {
            let _ = rx.await;
        }
    }

    /// Read the reduced (min, max) pair back (diagnostics).
    pub fn read_minmax(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> impl std::future::Future<Output = Result<[f32; 2], String>> + 'static {
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("minmax readback"),
            size: 8,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        encoder.copy_buffer_to_buffer(&self.minmax_buf, 0, &staging, 0, 8);
        queue.submit(Some(encoder.finish()));
        let (tx, rx) = futures_channel::oneshot::channel();
        staging.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        #[cfg(not(target_arch = "wasm32"))]
        device.poll(wgpu::Maintain::Wait);
        async move {
            rx.await
                .map_err(|_| "map_async dropped".to_string())?
                .map_err(|e| format!("map failed: {e:?}"))?;
            let pair: [f32; 2] = *bytemuck::from_bytes(&staging.slice(..).get_mapped_range());
            staging.unmap();
            Ok(pair)
        }
    }

    /// Read the raw heights back to the CPU (PNG export, tests).
    /// Returns an owned (`'static`) future so web callers can release any
    /// `RefCell` borrow before awaiting (the rAF loop re-borrows per frame).
    pub fn read_back(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> impl std::future::Future<Output = Result<Vec<f32>, String>> + 'static {
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: self.heights_buf.size(),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("readback"),
        });
        encoder.copy_buffer_to_buffer(&self.heights_buf, 0, &staging, 0, staging.size());
        queue.submit(Some(encoder.finish()));

        let (tx, rx) = futures_channel::oneshot::channel();
        staging.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        #[cfg(not(target_arch = "wasm32"))]
        device.poll(wgpu::Maintain::Wait);
        async move {
            rx.await
                .map_err(|_| "map_async dropped".to_string())?
                .map_err(|e| format!("map failed: {e:?}"))?;
            let data = bytemuck::cast_slice(&staging.slice(..).get_mapped_range()).to_vec();
            staging.unmap();
            Ok(data)
        }
    }
}
