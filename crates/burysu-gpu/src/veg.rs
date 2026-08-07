//! Vegetation: GPU placement, GPU drawing, nothing in between.
//!
//! The design question the shaders answer is *where* the instances come from.
//! Every obvious answer routes tens of thousands of transforms through the CPU
//! — and through the wasm boundary — every time the terrain moves, which is
//! every frame of a slider drag. So they never leave the GPU: a compute pass
//! reads the finished heightmap, walks a jittered grid, and appends what grows
//! at each slot straight into the instance buffer, incrementing the
//! `instanceCount` word of that species' `drawIndexedIndirect` arguments. The
//! render pass then issues one indirect draw per species and never learns how
//! many plants it drew.
//!
//! What that buys, concretely: changing the density is one dispatch of 256
//! workgroups. Moving the camera is nothing at all. And the placement reads
//! the *same* heightmap texture the terrain is displaced from, so a plant
//! cannot end up hovering over ground that moved after it was placed.
//!
//! Three things are deliberately not here, each because the target hardware
//! says so rather than because they were forgotten:
//!
//! * **No alpha test, no billboards.** V3D has no hidden-surface removal, no
//!   Forward Pixel Kill and no low-resolution Z, so discarded fragments are
//!   paid for in full and a cutout quad costs more than the solid geometry it
//!   was standing in for. These are small real meshes.
//! * **No LOD chain.** Arm's own guidance puts the draw-call budget at under
//!   500 per frame; three draws is 0.6% of that, and the win from splitting
//!   each species into near and far variants is smaller than the cost of
//!   keeping two meshes honest.
//! * **No per-frame depth sort.** Front-to-back ordering genuinely does matter
//!   on V3D — the belief that tilers make it irrelevant traces specifically to
//!   Imagination's hardware, which has HSR, and does not transfer. But sorting
//!   these on the GPU means a full radix sort per frame, which costs more than
//!   the overdraw it saves at this instance count. It is the first thing to
//!   revisit if the scatter grows.

use burysu_core::material_vegetation;

use crate::mesh::MeshData;

/// Opacity of foliage. Leaves are a thin scatter with sky behind them, and a
/// solid one reads as plastic; the trunk stays at 1.
const FOLIAGE: f32 = 0.80;

/// Slots per side of the placement grid — must match `veg_place.wgsl`, which
/// explains why it is this large.
const GRID: u32 = 394;
/// Instances a species can hold. Equal to the whole grid, so overflow is
/// arithmetically impossible: every slot places at most one plant. It is also
/// where the scatter's memory goes — three slices of 8 bytes each, so 3.7 MB,
/// paid once and never resized.
const SLICE: u32 = GRID * GRID;
const SPECIES: usize = 3;
/// `drawIndexedIndirect` argument words: index count, instance count, first
/// index, base vertex, first instance.
const ARG_WORDS: u32 = 5;
const INSTANCE_BYTES: u64 = 8;

/// Parameters the placement kernel reads. A storage buffer, not a uniform:
/// V3D misreads uniform-struct members past the first 16-byte slot in compute
/// stages (pi5-findings.md, diag t25).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct VegParams {
    seed: u32,
    slice: u32,
    _pad0: u32,
    _pad1: u32,
    density: f32,
    scale: f32,
    height_scale: f32,
    map_size: f32,
    water_level: f32,
    bare_flats: f32,
    steep_limit: f32,
    shore: f32,
    mix: [f32; 4],
    /// The material's own layer windows, `[alt0, alt1, slope0, slope1]` each.
    /// The kernel evaluates exactly the blend the fragment shader does and
    /// takes the ground-cover layer's share as its density — so the scatter
    /// cannot drift from the paint, which is the standard way this goes wrong.
    windows: [[f32; 4]; 4],
    /// Copied in from the normalisation uniform on the GPU — the CPU has never
    /// seen the heightmap's min and max, the reduction produces them.
    range: [f32; 2],
    _tail: [f32; 2],
}

/// One species' slice of the shared mesh.
struct Species {
    first_index: u32,
    index_count: u32,
    base_vertex: i32,
}

pub struct Vegetation {
    place_pipeline: wgpu::ComputePipeline,
    draw_pipeline: wgpu::RenderPipeline,
    place_bgl: wgpu::BindGroupLayout,
    draw_bgl: wgpu::BindGroupLayout,
    place_bg: wgpu::BindGroup,
    draw_bg: wgpu::BindGroup,
    params_buf: wgpu::Buffer,
    instance_buf: wgpu::Buffer,
    args_buf: wgpu::Buffer,
    vertex_buf: wgpu::Buffer,
    index_buf: wgpu::Buffer,
    species: [Species; SPECIES],
    /// What the current instance buffer was placed for. `None` means it holds
    /// nothing worth drawing.
    key: Option<PlacementKey>,
}

/// Everything the scatter depends on. The terrain's own key is folded in as a
/// generation counter by the caller, so a regenerated heightmap re-places even
/// when the vegetation settings did not move.
#[derive(Clone, Copy, PartialEq)]
pub struct PlacementKey {
    pub terrain_generation: u64,
    pub density: f32,
    pub scale: f32,
    pub water_level: f32,
    /// How much of the flat ground is left bare, 0..1.
    pub bare_flats: f32,
    /// Multiplier on every species' own steepness limit.
    pub steep_limit: f32,
    /// Shore width, as a multiple of the built-in beach band — plants stop
    /// where the sand starts, so widening one widens the other.
    pub shore: f32,
    pub mix: [f32; 3],
    /// The material's layer windows — changing the palette moves where the
    /// ground cover is, so it has to move the plants.
    pub windows: [[f32; 4]; 4],
}

impl Vegetation {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        color_format: wgpu::TextureFormat,
        mvp_tex: &wgpu::Texture,
        env_tex: &wgpu::Texture,
        shadow_map: &wgpu::Texture,
        hm_texture: &wgpu::Texture,
        norm_buf: &wgpu::Buffer,
        skyview: &wgpu::Texture,
    ) -> Self {
        let (mesh, species) = build_meshes();

        let vertex_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("veg vertices"),
            size: (mesh.vertices.len() * 4) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&vertex_buf, 0, bytemuck::cast_slice(&mesh.vertices));
        let index_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("veg indices"),
            size: (mesh.indices.len() * 4) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&index_buf, 0, bytemuck::cast_slice(&mesh.indices));

        let params_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("veg params"),
            size: std::mem::size_of::<VegParams>() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let instance_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("veg instances"),
            size: SLICE as u64 * SPECIES as u64 * INSTANCE_BYTES,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::VERTEX
                // `fence()` reads it back alongside `args_buf` -- both are
                // written by the same compute pass, but that does not by
                // itself guarantee both are barriered before a later read;
                // see the `fence()` doc comment.
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let args_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("veg draw args"),
            size: (SPECIES as u32 * ARG_WORDS) as u64 * 4,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::INDIRECT
                | wgpu::BufferUsages::COPY_DST
                // `fence()` reads it back through a staging buffer.
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });

        let storage_entry = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let texture_entry = |binding, visibility| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };

        let place_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("veg place bgl"),
            entries: &[
                storage_entry(0, true),
                storage_entry(1, false),
                storage_entry(2, false),
                texture_entry(3, wgpu::ShaderStages::COMPUTE),
            ],
        });
        let place_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("veg place"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(include_str!("lattice.wgsl"), include_str!("veg_place.wgsl")).into(),
            ),
        });
        let place_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("veg place"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("veg place layout"),
                    bind_group_layouts: &[&place_bgl],
                    push_constant_ranges: &[],
                }),
            ),
            module: &place_shader,
            entry_point: Some("place_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });

        let draw_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("veg draw bgl"),
            entries: &[
                texture_entry(0, wgpu::ShaderStages::VERTEX),
                texture_entry(1, wgpu::ShaderStages::VERTEX_FRAGMENT),
                texture_entry(2, wgpu::ShaderStages::FRAGMENT),
                texture_entry(3, wgpu::ShaderStages::VERTEX),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture_entry(5, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let draw_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("veg draw"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("skyview.wgsl"),
                    include_str!("vegetation.wgsl")
                )
                .into(),
            ),
        });
        let draw_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("veg draw"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("veg draw layout"),
                    bind_group_layouts: &[&draw_bgl],
                    push_constant_ranges: &[],
                }),
            ),
            vertex: wgpu::VertexState {
                module: &draw_shader,
                entry_point: Some("veg_vs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[
                    wgpu::VertexBufferLayout {
                        array_stride: 28,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![
                            0 => Float32x3, 1 => Float32x3, 4 => Float32
                        ],
                    },
                    wgpu::VertexBufferLayout {
                        array_stride: INSTANCE_BYTES,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &wgpu::vertex_attr_array![2 => Uint32, 3 => Uint32],
                    },
                ],
            },
            fragment: Some(wgpu::FragmentState {
                module: &draw_shader,
                entry_point: Some("veg_fs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    // A little transparency on the leaves, and the depth write
                    // left on. Sorted transparency would want the depth write
                    // off and a back-to-front pass; at this alpha the
                    // difference is a slightly hard edge where two canopies
                    // overlap, and the cost of a per-frame GPU sort is not
                    // worth paying for it.
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                // Two-sided: a blade of grass is one triangle and it is visible
                // from both sides of itself.
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: crate::DEPTH_FORMAT,
                depth_write_enabled: true,
                // Reversed-Z: nearer is *greater*. See `OrbitCamera::view_proj`.
                depth_compare: wgpu::CompareFunction::Greater,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        Self {
            place_pipeline,
            draw_pipeline,
            place_bg: make_place_bg(
                device,
                &place_bgl,
                &params_buf,
                &instance_buf,
                &args_buf,
                hm_texture,
            ),
            draw_bg: make_draw_bg(
                device, &draw_bgl, mvp_tex, env_tex, shadow_map, hm_texture, norm_buf, skyview,
            ),
            place_bgl,
            draw_bgl,
            params_buf,
            instance_buf,
            args_buf,
            vertex_buf,
            index_buf,
            species,
            key: None,
        }
    }

    /// The heightmap texture is replaced when the terrain changes size, and
    /// both bind groups name it.
    #[allow(clippy::too_many_arguments)]
    pub fn heightmap_changed(
        &mut self,
        device: &wgpu::Device,
        mvp_tex: &wgpu::Texture,
        env_tex: &wgpu::Texture,
        shadow_map: &wgpu::Texture,
        hm_texture: &wgpu::Texture,
        norm_buf: &wgpu::Buffer,
        skyview: &wgpu::Texture,
    ) {
        self.place_bg = make_place_bg(
            device,
            &self.place_bgl,
            &self.params_buf,
            &self.instance_buf,
            &self.args_buf,
            hm_texture,
        );
        self.draw_bg = make_draw_bg(
            device,
            &self.draw_bgl,
            mvp_tex,
            env_tex,
            shadow_map,
            hm_texture,
            norm_buf,
            skyview,
        );
        self.key = None;
    }

    /// Nothing to draw until a placement has run.
    pub fn is_placed(&self) -> bool {
        self.key.is_some()
    }

    pub fn clear(&mut self) {
        self.key = None;
    }

    /// Re-place if anything the scatter depends on moved. Returns true when a
    /// dispatch was encoded.
    #[allow(clippy::too_many_arguments)]
    pub fn place(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        norm_buf: &wgpu::Buffer,
        key: PlacementKey,
        map_size: u32,
        height_scale: f32,
        seed: u32,
    ) -> bool {
        if self.key == Some(key) {
            return false;
        }
        self.key = Some(key);

        queue.write_buffer(
            &self.params_buf,
            0,
            bytemuck::bytes_of(&VegParams {
                seed,
                slice: SLICE,
                _pad0: 0,
                _pad1: 0,
                density: key.density,
                scale: key.scale,
                height_scale,
                map_size: map_size as f32,
                water_level: key.water_level,
                bare_flats: key.bare_flats,
                steep_limit: key.steep_limit,
                shore: key.shore,
                mix: [key.mix[0], key.mix[1], key.mix[2], 0.0],
                windows: key.windows,
                range: [0.0, 1.0],
                _tail: [0.0; 2],
            }),
        );

        // Argument blocks with the counts zeroed — the kernel raises them.
        let mut args = Vec::with_capacity(SPECIES * ARG_WORDS as usize);
        for s in &self.species {
            args.extend_from_slice(&[s.index_count, 0, s.first_index, s.base_vertex as u32, 0]);
        }
        queue.write_buffer(&self.args_buf, 0, bytemuck::cast_slice(&args));

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("veg place"),
        });
        // The normalisation range rides in the params tail, the same way the
        // erosion filter gets it: produced on the GPU, never read back.
        encoder.copy_buffer_to_buffer(
            norm_buf,
            0,
            &self.params_buf,
            std::mem::offset_of!(VegParams, range) as u64,
            8,
        );
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("veg place pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.place_pipeline);
            pass.set_bind_group(0, &self.place_bg, &[]);
            pass.dispatch_workgroups((GRID * GRID).div_ceil(64), 1, 1);
        }
        queue.submit(Some(encoder.finish()));
        true
    }

    /// Resolves once the last `place()` call's GPU work has genuinely
    /// landed. `place()` is a `queue.submit()` of its own, entirely separate
    /// from the terrain/sky submissions `Renderer::wait_idle()` already
    /// fences on -- found this session (branch diag/webgpu-flicker-trace,
    /// see docs/WEBGPU-PLATFORM-NOTES.md B10) auditing every GPU-mutating
    /// call site for the same race that hit noise/erosion/sky-LUT earlier.
    ///
    /// Reads back both `args_buf` (the `drawIndexedIndirect` arguments) and
    /// `instance_buf` (the per-instance transforms `draw()`'s vertex stage
    /// reads), not just one -- the placement kernel writes both from the
    /// same compute pass, but a fence only proves what it itself reads (see
    /// docs/WEBGPU-PLATFORM-NOTES.md rule 5); a copy that touches only
    /// `args_buf` gives Dawn no reason to also barrier `instance_buf`.
    pub fn fence(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> impl std::future::Future<Output = ()> + 'static {
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("veg fence"),
            size: 32,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("veg fence"),
        });
        encoder.copy_buffer_to_buffer(&self.args_buf, 0, &staging, 0, 16);
        encoder.copy_buffer_to_buffer(&self.instance_buf, 0, &staging, 16, 16);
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

    /// One indirect draw per species. `firstInstance` stays 0 in every one of
    /// them — non-zero needs the `indirect-first-instance` feature, which
    /// compatibility mode does not have — so a species' slice is reached by
    /// offsetting the instance vertex buffer instead.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.draw_pipeline);
        pass.set_bind_group(0, &self.draw_bg, &[]);
        pass.set_vertex_buffer(0, self.vertex_buf.slice(..));
        pass.set_index_buffer(self.index_buf.slice(..), wgpu::IndexFormat::Uint32);
        for (i, _) in self.species.iter().enumerate() {
            let base = i as u64 * SLICE as u64 * INSTANCE_BYTES;
            pass.set_vertex_buffer(1, self.instance_buf.slice(base..));
            pass.draw_indexed_indirect(&self.args_buf, i as u64 * ARG_WORDS as u64 * 4);
        }
    }
}

fn make_place_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    params: &wgpu::Buffer,
    instances: &wgpu::Buffer,
    args: &wgpu::Buffer,
    hm: &wgpu::Texture,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("veg place bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: params.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: instances.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: args.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(
                    &hm.create_view(&wgpu::TextureViewDescriptor::default()),
                ),
            },
        ],
    })
}

#[allow(clippy::too_many_arguments)]
fn make_draw_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    mvp: &wgpu::Texture,
    env: &wgpu::Texture,
    shadow: &wgpu::Texture,
    hm: &wgpu::Texture,
    norm: &wgpu::Buffer,
    skyview: &wgpu::Texture,
) -> wgpu::BindGroup {
    let view = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor::default());
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("veg draw bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view(mvp)),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&view(env)),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&view(shadow)),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&view(hm)),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: norm.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(&view(skyview)),
            },
        ],
    })
}

/// The species mix a material preset grows, as the placement kernel wants it.
pub fn mix_for(material: &str) -> [f32; 3] {
    material_vegetation(material)
}

/// The material's layer windows, flattened for the placement kernel.
pub fn windows_for(material: &str) -> [[f32; 4]; 4] {
    let layers = burysu_core::material_layers(material);
    std::array::from_fn(|i| {
        let l = &layers[i];
        [l.alt[0], l.alt[1], l.slope[0], l.slope[1]]
    })
}

/// Grass, shrub and tree, in one vertex and one index buffer.
///
/// Real geometry rather than textured cutouts, which is a hardware decision:
/// with no HSR and no Forward Pixel Kill, a discarded fragment on V3D costs
/// exactly as much as a drawn one, so an alpha-tested quad is more expensive
/// than the handful of triangles it stands in for — and it needs a texture
/// atlas, which is payload we do not have to spend.
///
/// Sizes are in world units against a 2-unit map. They are not to scale with
/// anything; they are the size at which a landscape reads as vegetated from
/// the distance this app is looked at.
fn build_meshes() -> (MeshData, [Species; SPECIES]) {
    let mut v: Vec<f32> = Vec::new();
    let mut idx: Vec<u32> = Vec::new();
    let mut out = Vec::new();

    // Position, normal, and opacity. The last one is per *vertex* because a
    // tree is two materials: the canopy is a thin scatter of leaves and reads
    // wrong as a solid, while the trunk is wood and reads wrong as anything
    // else.
    let push = |verts: &[([f32; 3], [f32; 3], f32)],
                tris: &[[u32; 3]],
                v: &mut Vec<f32>,
                idx: &mut Vec<u32>| {
        let base_vertex = (v.len() / 7) as i32;
        let first_index = idx.len() as u32;
        for (p, n, a) in verts {
            v.extend_from_slice(&[p[0], p[1], p[2], n[0], n[1], n[2], *a]);
        }
        for t in tris {
            idx.extend_from_slice(t);
        }
        Species {
            first_index,
            index_count: (tris.len() * 3) as u32,
            base_vertex,
        }
    };

    // --- grass: three blades leaning out of one point.
    {
        const H: f32 = 0.0032;
        const W: f32 = 0.0007;
        let mut verts = Vec::new();
        let mut tris = Vec::new();
        for b in 0..3 {
            let a = std::f32::consts::TAU * b as f32 / 3.0 + 0.4;
            let (c, s) = (a.cos(), a.sin());
            let lean = 0.45;
            let i = verts.len() as u32;
            // The normal faces along the blade's own across-direction, which
            // for a two-sided fragment shader is all it needs to know.
            let n = [-s, 0.35, c];
            verts.push(([-s * W, 0.0, c * W], n, 1.0));
            verts.push(([s * W, 0.0, -c * W], n, 1.0));
            verts.push(([c * H * lean, H, s * H * lean], n, FOLIAGE));
            tris.push([i, i + 1, i + 2]);
        }
        out.push(push(&verts, &tris, &mut v, &mut idx));
    }

    // --- shrub: an octahedron, squashed.
    {
        const R: f32 = 0.0030;
        const H: f32 = 0.0046;
        let verts = vec![
            ([0.0, H, 0.0], [0.0, 1.0, 0.0], FOLIAGE),
            ([R, H * 0.45, 0.0], [1.0, 0.2, 0.0], FOLIAGE),
            ([0.0, H * 0.45, R], [0.0, 0.2, 1.0], FOLIAGE),
            ([-R, H * 0.45, 0.0], [-1.0, 0.2, 0.0], FOLIAGE),
            ([0.0, H * 0.45, -R], [0.0, 0.2, -1.0], FOLIAGE),
            ([0.0, 0.0, 0.0], [0.0, -1.0, 0.0], 1.0),
        ];
        let tris = vec![
            [0, 1, 2],
            [0, 2, 3],
            [0, 3, 4],
            [0, 4, 1],
            [5, 2, 1],
            [5, 3, 2],
            [5, 4, 3],
            [5, 1, 4],
        ];
        out.push(push(&verts, &tris, &mut v, &mut idx));
    }

    // --- tree: a conifer — five-sided canopy on a short stem.
    {
        const R: f32 = 0.0034;
        const H: f32 = 0.0125;
        const STEM: f32 = 0.0030;
        let mut verts = vec![([0.0, H, 0.0], [0.0, 1.0, 0.0], FOLIAGE)];
        let mut tris = Vec::new();
        for k in 0..5u32 {
            verts.push((
                [
                    (std::f32::consts::TAU * k as f32 / 5.0).cos() * R,
                    STEM,
                    (std::f32::consts::TAU * k as f32 / 5.0).sin() * R,
                ],
                [
                    (std::f32::consts::TAU * k as f32 / 5.0).cos(),
                    0.45,
                    (std::f32::consts::TAU * k as f32 / 5.0).sin(),
                ],
                FOLIAGE,
            ));
        }
        for k in 0..5u32 {
            tris.push([0, 1 + k, 1 + (k + 1) % 5]);
        }
        // Stem: one crossed pair, thin enough to read as a trunk.
        let base = verts.len() as u32;
        const T: f32 = 0.0005;
        for k in 0..2u32 {
            let a = std::f32::consts::FRAC_PI_2 * k as f32;
            let (c, s) = (a.cos(), a.sin());
            let n = [-s, 0.0, c];
            let i = base + k * 4;
            // The trunk stays solid: it is wood.
            verts.push(([-c * T, 0.0, -s * T], n, 1.0));
            verts.push(([c * T, 0.0, s * T], n, 1.0));
            verts.push(([c * T, STEM, s * T], n, 1.0));
            verts.push(([-c * T, STEM, -s * T], n, 1.0));
            tris.push([i, i + 1, i + 2]);
            tris.push([i, i + 2, i + 3]);
        }
        out.push(push(&verts, &tris, &mut v, &mut idx));
    }

    let species: [Species; SPECIES] = out.try_into().unwrap_or_else(|_| unreachable!());
    (
        MeshData {
            vertices: v,
            indices: idx,
        },
        species,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every index has to land inside its own species' vertices, and the whole
    /// thing has to fit the one shared buffer — `base_vertex` and
    /// `first_index` are written straight into the indirect arguments, so a
    /// mistake here is a GPU-side out-of-bounds rather than a panic.
    #[test]
    fn the_species_meshes_are_well_formed() {
        let (mesh, species) = build_meshes();
        let vertex_count = mesh.vertices.len() / 7;
        assert_eq!(mesh.vertices.len() % 7, 0);
        for (i, s) in species.iter().enumerate() {
            assert!(s.index_count > 0, "species {i} has no triangles");
            assert_eq!(s.index_count % 3, 0);
            let range = s.first_index as usize..(s.first_index + s.index_count) as usize;
            for &local in &mesh.indices[range] {
                let global = s.base_vertex as usize + local as usize;
                assert!(
                    global < vertex_count,
                    "species {i}: index {local} + base {} is past {vertex_count} vertices",
                    s.base_vertex
                );
            }
        }
        let total: u32 = species.iter().map(|s| s.index_count).sum();
        assert_eq!(total as usize, mesh.indices.len(), "unreachable triangles");
    }

    /// Nothing may poke below its own base: the placement kernel puts the
    /// origin exactly on the ground, so a vertex at negative y is buried.
    #[test]
    fn nothing_sinks_into_the_ground() {
        let (mesh, _) = build_meshes();
        for chunk in mesh.vertices.chunks_exact(7) {
            assert!(chunk[1] >= 0.0, "vertex below the ground plane: {chunk:?}");
        }
    }
}
