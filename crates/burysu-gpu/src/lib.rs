//! burysu-gpu: the wgpu renderer. Platform-agnostic — the caller creates the
//! `wgpu::Instance` and `Surface` (from a canvas on the web, a window
//! natively) and hands them over. This is what lets the same crate run in
//! headless native tests (FSD §7).

mod camera;
mod noise;

pub use camera::OrbitCamera;
pub use noise::NoiseGen;

use burysu_core::{Heightmap, NoiseParams};

const GRID_N: u32 = 256;
const EXTENT: f32 = 2.0;
const HEIGHT_SCALE: f32 = 0.55;
pub const DEFAULT_HM_SIZE: u32 = 256;

// Matches terrain.wgsl `Params` — a single vec4. The mvp travels in a 4×1
// rgba32float texture instead of a uniform: V3D (Pi 5) GLES misreads
// multi-slot uniform structs, so every uniform block stays ≤16 bytes
// (see terrain.wgsl header + pi5-findings.md).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms {
    params: [f32; 4],
}

/// Where frames go. `Surface` is the normal WebGPU canvas swapchain.
/// `Offscreen` renders to a texture and reads it back — the presentation
/// fallback for platforms where Chromium cannot composite WebGPU canvases
/// (Pi 5 / Linux-GLES, see docs/pi5-findings.md), and the basis for native
/// golden-image tests.
enum Target {
    Surface(wgpu::Surface<'static>),
    Offscreen {
        texture: wgpu::Texture,
        view: wgpu::TextureView,
        staging: wgpu::Buffer,
        /// copy_texture_to_buffer row stride (256-byte aligned).
        padded_bpr: u32,
        width: u32,
        height: u32,
    },
}

pub struct Renderer {
    target: Target,
    device: wgpu::Device,
    queue: wgpu::Queue,
    fill_pipeline: wgpu::RenderPipeline,
    wire_pipeline: wgpu::RenderPipeline,
    bgl: wgpu::BindGroupLayout,
    bind_group: wgpu::BindGroup,
    uniform_buf: wgpu::Buffer,
    norm_buf: wgpu::Buffer,
    mvp_tex: wgpu::Texture,
    tri_index_buf: wgpu::Buffer,
    tri_index_count: u32,
    wire_index_buf: wgpu::Buffer,
    wire_index_count: u32,
    hm_texture: wgpu::Texture,
    noise: NoiseGen,
    depth_view: wgpu::TextureView,
    aspect: f32,
}

impl Renderer {
    pub async fn new(
        instance: &wgpu::Instance,
        surface: wgpu::Surface<'static>,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        Self::new_inner(instance, Some(surface), width, height).await
    }

    /// Renderer with no swapchain: frames are read back via
    /// [`Renderer::render_offscreen`]. See [`Target::Offscreen`].
    pub async fn new_offscreen(
        instance: &wgpu::Instance,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        Self::new_inner(instance, None, width, height).await
    }

    async fn new_inner(
        instance: &wgpu::Instance,
        surface: Option<wgpu::Surface<'static>>,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: surface.as_ref(),
                force_fallback_adapter: false,
            })
            .await
            .ok_or("no suitable GPU adapter (is WebGPU enabled?)")?;

        let (device, queue) = adapter
            .request_device(
                &wgpu::DeviceDescriptor {
                    label: Some("burysu"),
                    required_features: wgpu::Features::empty(),
                    // Conservative limits: keep the Pi-class tier viable (FSD §5).
                    required_limits: wgpu::Limits::downlevel_defaults(),
                    memory_hints: wgpu::MemoryHints::default(),
                },
                None,
            )
            .await
            .map_err(|e| format!("request_device failed: {e}"))?;

        let (target, format) = match surface {
            Some(surface) => {
                let caps = surface.get_capabilities(&adapter);
                let format = caps.formats[0];
                let config = wgpu::SurfaceConfiguration {
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    format,
                    width,
                    height,
                    present_mode: wgpu::PresentMode::Fifo,
                    alpha_mode: wgpu::CompositeAlphaMode::Opaque,
                    view_formats: vec![],
                    desired_maximum_frame_latency: 2,
                };
                surface.configure(&device, &config);
                (Target::Surface(surface), format)
            }
            None => {
                // sRGB target so read-back bytes are display-encoded, exactly
                // what 2D-canvas putImageData (and PNG goldens) expect.
                let format = wgpu::TextureFormat::Rgba8UnormSrgb;
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("offscreen color"),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                    view_formats: &[],
                });
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                let padded_bpr = (width * 4).div_ceil(256) * 256;
                let staging = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("offscreen staging"),
                    size: padded_bpr as u64 * height as u64,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });
                (
                    Target::Offscreen {
                        texture,
                        view,
                        staging,
                        padded_bpr,
                        width,
                        height,
                    },
                    format,
                )
            }
        };

        let noise = NoiseGen::new(&device, DEFAULT_HM_SIZE);
        let hm_texture = create_hm_texture(&device, DEFAULT_HM_SIZE);

        // --- Uniforms + bind group
        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("uniforms"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // (min, max, hm_size, pad) — see terrain.wgsl `Norm`.
        // COPY_SRC so debug_dump can verify what the shader actually reads.
        let norm_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("norm"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        // mvp as a 4×1 rgba32float texture (one column per texel).
        let mvp_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("mvp"),
            size: wgpu::Extent3d {
                width: 4,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        // Per-stage uniform buffers (no VERTEX|FRAGMENT sharing) — V3D GLES
        // misreads shared blocks / multi-slot structs in the fragment stage.
        let uniform_entry = |binding, visibility| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("terrain bgl"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::VERTEX),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                uniform_entry(2, wgpu::ShaderStages::VERTEX),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let bind_group = make_bind_group(
            &device,
            &bgl,
            &uniform_buf,
            &norm_buf,
            &mvp_tex,
            &hm_texture,
        );

        // --- Index buffers (vertices are synthesized from vertex_index)
        let (tri, wire) = grid_indices(GRID_N);
        let tri_index_buf = make_index_buf(&device, &queue, "grid tris", &tri);
        let wire_index_buf = make_index_buf(&device, &queue, "grid wires", &wire);

        // --- Pipelines
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("terrain"),
            source: wgpu::ShaderSource::Wgsl(include_str!("terrain.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("terrain layout"),
            bind_group_layouts: &[&bgl],
            push_constant_ranges: &[],
        });
        let make_pipeline = |fs: &str, topology| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fs),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth24Plus,
                    depth_write_enabled: true,
                    depth_compare: wgpu::CompareFunction::Less,
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            })
        };
        let fill_pipeline = make_pipeline("fs_main", wgpu::PrimitiveTopology::TriangleList);
        let wire_pipeline = make_pipeline("fs_wire", wgpu::PrimitiveTopology::LineList);

        let depth_view = create_depth(&device, width, height);

        let mut renderer = Self {
            target,
            device,
            queue,
            fill_pipeline,
            wire_pipeline,
            bgl,
            bind_group,
            uniform_buf,
            norm_buf,
            mvp_tex,
            tri_index_buf,
            tri_index_count: tri.len() as u32,
            wire_index_buf,
            wire_index_count: wire.len() as u32,
            hm_texture,
            noise,
            depth_view,
            aspect: width as f32 / height as f32,
        };
        renderer.regenerate(&NoiseParams::default(), DEFAULT_HM_SIZE);
        Ok(renderer)
    }

    pub fn heightmap_size(&self) -> u32 {
        self.noise.size()
    }

    /// The wgpu device — exposed so the platform layer can install an
    /// uncaptured-error hook (wgpu's internal error scopes otherwise swallow
    /// browser-side validation errors silently).
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// Generate a fresh heightmap on the GPU (CPU for diamond-square) and
    /// hand it to the render pipeline. Cheap enough to call per keystroke.
    pub fn regenerate(&mut self, params: &NoiseParams, size: u32) {
        self.resize_heightmap(size);
        self.noise.generate(&self.device, &self.queue, params);
        self.sync_to_texture();
    }

    /// Replace the heightmap with imported data (PNG import).
    /// Size must be a power of two in [64, 2048] — 2048 keeps us under the
    /// Pi compat-mode texture limit with headroom (pi5-findings.md).
    pub fn import_heightmap(&mut self, hm: &Heightmap) -> Result<(), String> {
        if !hm.size.is_power_of_two() || !(64..=2048).contains(&hm.size) {
            return Err(format!(
                "heightmap size must be a power of two in [64, 2048], got {}",
                hm.size
            ));
        }
        self.resize_heightmap(hm.size);
        self.noise
            .upload(&self.device, &self.queue, bytemuck::cast_slice(&hm.data));
        self.sync_to_texture();
        Ok(())
    }

    /// Read the current heightmap back (PNG export). Normalized to [0,1].
    /// Owned future — safe to await after dropping any `RefCell` borrow.
    pub fn export_heightmap(
        &self,
    ) -> impl std::future::Future<Output = Result<Heightmap, String>> + 'static {
        let size = self.noise.size();
        let raw = self.noise.read_back(&self.device, &self.queue);
        async move { Ok(Heightmap::from_raw(size, raw.await?)) }
    }

    /// Resolves when all GPU work submitted so far has completed — used to
    /// time generation (NFR-4 checkpoint on the Pi). Owned future.
    pub fn wait_idle(&self) -> impl std::future::Future<Output = ()> + 'static {
        self.noise.fence(&self.device, &self.queue)
    }

    /// Diagnostic snapshot of the generation pipeline: CPU-side min/max/mean
    /// of the raw heights buffer vs the GPU-reduced (min, max) pair that
    /// normalization uses. If the two disagree, the reduction (or its copy
    /// into the norm uniform) is broken on this backend.
    pub fn debug_dump(&self) -> impl std::future::Future<Output = String> + 'static {
        let heights = self.noise.read_back(&self.device, &self.queue);
        let minmax = self.noise.read_minmax(&self.device, &self.queue);
        // Read the norm uniform itself — what the vertex shader actually sees.
        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("norm readback"),
            size: 16,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        encoder.copy_buffer_to_buffer(&self.norm_buf, 0, &staging, 0, 16);
        self.queue.submit(Some(encoder.finish()));
        let (tx, rx) = futures_channel::oneshot::channel();
        staging.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        #[cfg(not(target_arch = "wasm32"))]
        self.device.poll(wgpu::Maintain::Wait);
        let norm = async move {
            rx.await.ok()?.ok()?;
            let v: [f32; 4] = *bytemuck::from_bytes(&staging.slice(..).get_mapped_range());
            staging.unmap();
            Some(v)
        };
        async move {
            let norm = norm.await;
            match (heights.await, minmax.await) {
                (Ok(h), Ok(mm)) => {
                    let (mut min, mut max, mut sum) = (f32::MAX, f32::MIN, 0.0f64);
                    for v in &h {
                        min = min.min(*v);
                        max = max.max(*v);
                        sum += *v as f64;
                    }
                    format!(
                        "heights: n={} cpu_min={min:.4} cpu_max={max:.4} mean={:.4} first={:?} | gpu_minmax=({:.4}, {:.4}) | norm_uniform={norm:?}",
                        h.len(),
                        sum / h.len() as f64,
                        &h[..4.min(h.len())],
                        mm[0],
                        mm[1],
                    )
                }
                (a, b) => format!("debug_dump failed: heights={a:?} minmax={b:?}"),
            }
        }
    }

    fn resize_heightmap(&mut self, size: u32) {
        if size != self.noise.size() {
            self.noise.resize(&self.device, size);
            self.hm_texture = create_hm_texture(&self.device, size);
            self.bind_group = make_bind_group(
                &self.device,
                &self.bgl,
                &self.uniform_buf,
                &self.norm_buf,
                &self.mvp_tex,
                &self.hm_texture,
            );
        }
        // norm.z = heightmap texel size (min/max land via buffer copy below).
        self.queue.write_buffer(
            &self.norm_buf,
            8,
            bytemuck::cast_slice(&[size as f32, 0.0f32]),
        );
    }

    /// Copy the freshly generated heights + min/max into what the render
    /// pipeline reads. GPU-to-GPU only; no readback.
    fn sync_to_texture(&mut self) {
        let size = self.noise.size();
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("sync"),
            });
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer: self.noise.heights_buf(),
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(size * 4),
                    rows_per_image: Some(size),
                },
            },
            wgpu::TexelCopyTextureInfo {
                texture: &self.hm_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
        );
        // Global (min, max) pair → norm uniform (x, y).
        encoder.copy_buffer_to_buffer(self.noise.minmax_buf(), 0, &self.norm_buf, 0, 8);
        self.queue.submit(Some(encoder.finish()));
    }

    fn write_frame_uniforms(&self, camera: &OrbitCamera, t: f32) {
        let uniforms = Uniforms {
            params: [GRID_N as f32, EXTENT, HEIGHT_SCALE, t],
        };
        self.queue
            .write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&uniforms));
        let mvp = camera.view_proj(self.aspect).to_cols_array_2d();
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.mvp_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&mvp),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(64),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 4,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
    }

    fn encode_scene(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        wireframe: bool,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("terrain pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.53,
                        g: 0.65,
                        b: 0.78,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_bind_group(0, &self.bind_group, &[]);
        if wireframe {
            pass.set_pipeline(&self.wire_pipeline);
            pass.set_index_buffer(self.wire_index_buf.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..self.wire_index_count, 0, 0..1);
        } else {
            pass.set_pipeline(&self.fill_pipeline);
            pass.set_index_buffer(self.tri_index_buf.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..self.tri_index_count, 0, 0..1);
        }
    }

    /// Render one frame to the swapchain. `t` is seconds since start (drives
    /// the sun only). Only valid for renderers created with [`Renderer::new`].
    pub fn render(
        &mut self,
        camera: &OrbitCamera,
        t: f32,
        wireframe: bool,
    ) -> Result<(), wgpu::SurfaceError> {
        let Target::Surface(surface) = &self.target else {
            unreachable!("render() called on an offscreen renderer");
        };
        self.write_frame_uniforms(camera, t);
        let frame = surface.get_current_texture()?;
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        self.encode_scene(&mut encoder, &view, wireframe);
        self.queue.submit(Some(encoder.finish()));
        frame.present();
        Ok(())
    }

    /// Render one frame offscreen and read it back as tightly packed RGBA8
    /// (sRGB-encoded) rows — ready for 2D-canvas `putImageData` or a PNG
    /// golden. Owned future; await it before the next call (the staging
    /// buffer is reused). Only valid for [`Renderer::new_offscreen`].
    pub fn render_offscreen(
        &mut self,
        camera: &OrbitCamera,
        t: f32,
        wireframe: bool,
    ) -> impl std::future::Future<Output = Result<Vec<u8>, String>> + 'static {
        let Target::Offscreen {
            texture,
            view,
            staging,
            padded_bpr,
            width,
            height,
        } = &self.target
        else {
            unreachable!("render_offscreen() called on a surface renderer");
        };
        let (staging, padded_bpr, width, height) = (staging.clone(), *padded_bpr, *width, *height);
        self.write_frame_uniforms(camera, t);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        self.encode_scene(&mut encoder, view, wireframe);
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bpr),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit(Some(encoder.finish()));

        let (tx, rx) = futures_channel::oneshot::channel();
        staging.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        #[cfg(not(target_arch = "wasm32"))]
        self.device.poll(wgpu::Maintain::Wait);
        async move {
            rx.await
                .map_err(|_| "map_async dropped".to_string())?
                .map_err(|e| format!("map failed: {e:?}"))?;
            let row_bytes = (width * 4) as usize;
            let mut pixels = Vec::with_capacity(row_bytes * height as usize);
            {
                let range = staging.slice(..).get_mapped_range();
                for row in range.chunks_exact(padded_bpr as usize) {
                    pixels.extend_from_slice(&row[..row_bytes]);
                }
            }
            staging.unmap();
            Ok(pixels)
        }
    }
}

/// Triangle-list and line-list index sets for an n×n vertex grid.
fn grid_indices(n: u32) -> (Vec<u32>, Vec<u32>) {
    let mut tri = Vec::with_capacity(((n - 1) * (n - 1) * 6) as usize);
    let mut wire = Vec::with_capacity((n * (n - 1) * 4) as usize);
    for z in 0..n {
        for x in 0..n {
            let i = z * n + x;
            if x + 1 < n {
                wire.extend_from_slice(&[i, i + 1]);
            }
            if z + 1 < n {
                wire.extend_from_slice(&[i, i + n]);
            }
            if x + 1 < n && z + 1 < n {
                tri.extend_from_slice(&[i, i + n, i + 1, i + 1, i + n, i + n + 1]);
            }
        }
    }
    (tri, wire)
}

fn make_index_buf(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    indices: &[u32],
) -> wgpu::Buffer {
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: (indices.len() * 4) as u64,
        usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&buf, 0, bytemuck::cast_slice(indices));
    buf
}

fn create_hm_texture(device: &wgpu::Device, size: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("heightmap"),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn make_bind_group(
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    uniform_buf: &wgpu::Buffer,
    norm_buf: &wgpu::Buffer,
    mvp_tex: &wgpu::Texture,
    hm_texture: &wgpu::Texture,
) -> wgpu::BindGroup {
    let hm_view = hm_texture.create_view(&wgpu::TextureViewDescriptor::default());
    let mvp_view = mvp_tex.create_view(&wgpu::TextureViewDescriptor::default());
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("terrain bg"),
        layout: bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&hm_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: norm_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&mvp_view),
            },
        ],
    })
}

fn create_depth(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth24Plus,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}
