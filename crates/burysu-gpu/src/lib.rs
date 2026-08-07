//! burysu-gpu: the wgpu renderer. Platform-agnostic — the caller creates the
//! `wgpu::Instance` and `Surface` (from a canvas on the web, a window
//! natively) and hands them over. This is what lets the same crate run in
//! headless native tests (FSD §7).

mod camera;
mod mesh;
mod noise;
pub mod sky_lut;
pub mod veg;

pub use camera::OrbitCamera;
pub use noise::NoiseGen;

use std::collections::HashMap;

use burysu_core::srgb_to_linear;
use burysu_core::{
    ErosionFilter, ErosionKind, Heightmap, Masks, NoiseParams, ObjectKind, Scene, Sea, Sky, Strata,
    Stroke, TerrainSource,
};
use glam::{EulerRot, Mat4, Quat, Vec3};
use mesh::{MeshData, MeshKind};

/// The whole input to the terrain chain: generate → paint → bed → erode →
/// thermal → hydraulic → beach. Every one of these changing means re-deriving
/// from a fresh base, and none of them changing means there is nothing to do.
///
/// The painted strokes are in here because two of the five channels move the
/// ground, so a stroke is as much a part of the chain as a slider is. Comparing
/// a stroke list per frame is a few thousand floats — bounded by
/// `paint::MAX_STROKES` — against a key that already carries an embedded PNG.
///
/// The quantised (water level, shore width) pair is in here because the beach
/// terrace is part of the chain: moving the water re-planes the strand, and so
/// does widening it.
type TerrainKey = (
    TerrainSource,
    u32,
    Option<Strata>,
    Option<ErosionFilter>,
    u32,
    u32,
    (i32, i32),
    Vec<Stroke>,
);

/// Ceiling on the display grid. Not the grid itself — see [`grid_for`].
///
/// **Why there is a policy here at all.** The grid and the heightmap have
/// always been independent resolutions, and the grid was fixed at 256 while
/// the map went to 2048. Above 256² that made the *mesh* the limit rather than
/// the data, which is the wrong way round on a product whose headline filter
/// carves detail measured in texels. Measured as high-frequency energy in a
/// 640×480 frame of the default eroded landform (mean |Laplacian| of
/// luminance, which is what "you can see the gullies" reduces to):
///
/// | map ↓ / grid → | 256 | 512 | 1024 |
/// |---|---|---|---|
/// | 256²  |  9.84 |  9.78 | 10.76 |
/// | 512²  | 10.71 | 12.97 | 13.71 |
/// | 1024² | 12.07 | 14.57 | 16.26 |
///
/// Two readings decide the policy. **A 256² map is already fully resolved by a
/// 256 grid** — the extra vertices buy nothing (9.84 → 9.78 is the bilinear
/// surface being smoothed, not detail appearing), so the default scene pays
/// nothing and changes not at all. And **a 512² map gains 21% by matching the
/// grid to it**, of which going on to 1024 adds only another 6%.
///
/// The cost is vertices, and it is not free: on the software rasterizer the
/// native tests run on, one frame of a 512² map costs 1.2 ms at grid 256,
/// 1.8 ms at 512 and 3.4 ms at 1024. So the grid follows the map to 512 and
/// stops. 1024 needs the device-tier switch (M6) before it can be offered:
/// its index buffers alone are 42 MB, and the Pi tier is a release gate that
/// cannot be signed off from here.
const GRID_MAX: u32 = 512;

/// Vertices per side for a map of `size`. Equal to the map where that is
/// affordable, so a grid vertex lands on a heightmap texel and the mesh
/// carries what the filter cut.
fn grid_for(size: u32) -> u32 {
    size.clamp(2, GRID_MAX)
}
/// Ceiling on simulated-erosion passes. The document holds an amount, not a
/// click count, so a hand-edited file (or a stray REPL line) could otherwise
/// ask for an arbitrarily long dispatch loop on every scene sync.
pub const MAX_SIM_PASSES: u32 = 240;
/// Width of the terrain material lookup: 4 layers × 2 texels, the beach, and
/// three sediment tones — one per erosion band.
const MATERIAL_TEXELS: u32 = 12;
/// FSD §5 device-tier default (Pi keeps 1024²).
const SHADOW_MAP_SIZE: u32 = 1024;
/// Width of the environment table. See `write_environment` for the layout.
const ENV_TEXELS: u32 = 12;
const EXTENT: f32 = 2.0;
/// Height scale to draw water and objects against when no terrain is visible.
/// Shared with the picker rather than copied, so a click always lands where
/// the pixel is (`pick_scene` falls back to the same constant).
use burysu_core::scene::DEFAULT_TERRAIN_HEIGHT_SCALE as HEIGHT_SCALE;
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

/// One uploaded unit mesh, shared by all objects of its kind.
struct GpuMesh {
    vertex_buf: wgpu::Buffer,
    index_buf: wgpu::Buffer,
    index_count: u32,
}

/// A scene object mirrored into GPU state (everything except terrain).
/// Matrices ride a 4×2 rgba32float texture per object — row 0 is the
/// combined MVP (rewritten every frame), row 1 the model matrix (rewritten
/// on scene sync) — following the V3D layout rules (pi5-findings.md).
/// One object's GPU side. These are **pooled by slot**, not rebuilt: the
/// resources here depend only on the *shape* of the draw list, and the bind
/// groups reference textures the renderer creates once and never replaces, so
/// a slot stays valid across every scene change and only its contents are
/// rewritten.
struct ObjectDraw {
    mesh: MeshKind,
    model: Mat4,
    mats_tex: wgpu::Texture,
    color_buf: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    water_bind_group: wgpu::BindGroup,
    shadow_bind_group: wgpu::BindGroup,
    transparent: bool,
    /// Drawn by the water pipeline, which shades against the terrain under it.
    water: bool,
}

pub struct Renderer {
    target: Target,
    /// The format every pipeline writes and every view is created with. Always
    /// sRGB — see `present_format`.
    color_format: wgpu::TextureFormat,
    device: wgpu::Device,
    queue: wgpu::Queue,
    fill_pipeline: wgpu::RenderPipeline,
    wire_pipeline: wgpu::RenderPipeline,
    bgl: wgpu::BindGroupLayout,
    bind_group: wgpu::BindGroup,
    uniform_buf: wgpu::Buffer,
    norm_buf: wgpu::Buffer,
    mvp_tex: wgpu::Texture,
    /// Test-only ceiling on the display grid, so a suite can render the *same*
    /// map at two grid resolutions and compare. Comparing two different maps
    /// instead makes the measurement depend on how busily the adapter
    /// rasterizes, which is how the detail test came to pass on CI's software
    /// rasterizer carrying the exact regression it was written to catch.
    #[doc(hidden)]
    pub grid_cap: Option<u32>,
    /// Vertices per side of the display grid — [`grid_for`] of the map size.
    /// Held rather than recomputed because the index buffers below are built
    /// against it, and rebuilding them is the expensive half.
    grid_n: u32,
    tri_index_buf: wgpu::Buffer,
    tri_index_count: u32,
    /// Built the first time the wireframe is switched on, and thrown away when
    /// the grid changes. It is the same size as the fill buffer and most
    /// sessions never draw one: 4 MB at grid 512, for a key that may never be
    /// pressed.
    wire_index: Option<(wgpu::Buffer, u32)>,
    hm_texture: wgpu::Texture,
    /// Ridge map companion to `hm_texture`, already scaled by each band's own
    /// sediment opacity — see `erosion::sample`.
    ridge_texture: wgpu::Texture,
    /// The erosion filter's band lines, so the material can pick which of its
    /// three sediment tones to paint. `treeline`, `snowline`, `blend`.
    sediment_bands: [f32; 3],
    /// Level of the first visible water plane, in normalized height units, or
    /// −1 when the scene is dry.
    water_level: f32,
    /// How far the shore reaches, as a multiple of the built-in beach band —
    /// `ObjectKind::WaterPlane::shore`. Held next to the level rather than
    /// re-read from the scene, because four passes want it and only one of them
    /// runs on a scene sync.
    shore: f32,
    noise: NoiseGen,
    depth_view: wgpu::TextureView,
    aspect: f32,
    // --- scene mirror (M2) ---
    mesh_bgl: wgpu::BindGroupLayout,
    mesh_opaque: wgpu::RenderPipeline,
    mesh_transparent: wgpu::RenderPipeline,
    water_bgl: wgpu::BindGroupLayout,
    water_pipeline: wgpu::RenderPipeline,
    vegetation: veg::Vegetation,
    /// The physical sky's lookup tables. Rebuilt when the sun or the
    /// atmosphere moves, and read by the dome and by every ambient term.
    sky_tables: sky_lut::SkyTables,
    /// Bumped whenever the heights change, so the scatter re-places without
    /// having to compare a heightmap against itself.
    terrain_generation: u64,
    meshes: HashMap<MeshKind, GpuMesh>,
    object_draws: Vec<ObjectDraw>,
    /// Everything that decides the heights, so an unrelated document change
    /// does not re-run the chain.
    terrain_cache: Option<TerrainKey>,
    /// The stroke list the uploaded masks were drawn from, and the masks
    /// themselves. A second cache nested inside the terrain one: the chain
    /// re-runs whenever any slider moves, but rasterizing five hundred strokes
    /// is far too much to redo on every tick of a drag that did not touch the
    /// painting.
    paint_cache: Vec<Stroke>,
    paint_masks: Masks,
    terrain_visible: bool,
    terrain_height_scale: f32,
    selected: Option<burysu_core::ObjectId>,
    // --- sky/environment (M3) ---
    env_tex: wgpu::Texture,
    material_tex: wgpu::Texture,
    invvp_tex: wgpu::Texture,
    sky_pipeline: wgpu::RenderPipeline,
    sky_bind_group: wgpu::BindGroup,
    // --- shadow map (M3) ---
    shadow_map: wgpu::Texture,
    shadow_depth: wgpu::TextureView,
    sun_dir: Vec3,
    cloud_coverage: f32,
    cloud_scale: f32,
    cloud_softness: f32,
    terrain_shadow_pipeline: wgpu::RenderPipeline,
    mesh_shadow_pipeline: wgpu::RenderPipeline,
    terrain_shadow_bgl: wgpu::BindGroupLayout,
    terrain_shadow_bind_group: wgpu::BindGroup,
    mesh_shadow_bgl: wgpu::BindGroupLayout,
    /// The sun-depth map is a function of the geometry and the sun, and of
    /// neither the camera nor the clock — so it survives between frames.
    /// Re-rendering it every frame cost a second full pass over the 256²
    /// terrain grid to arrive at the same texture.
    shadow_dirty: bool,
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
                    required_limits: compat_limits(),
                    memory_hints: wgpu::MemoryHints::default(),
                },
                None,
            )
            .await
            .map_err(|e| format!("request_device failed: {e}"))?;

        let (target, format) = match surface {
            Some(surface) => {
                let caps = surface.get_capabilities(&adapter);
                // Whatever the platform offers, unreinterpreted. In a browser
                // this is never sRGB, so `shader_must_encode` will be true and
                // the fragment stages apply the transfer function themselves.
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
        let ridge_texture = create_hm_texture(&device, DEFAULT_HM_SIZE);

        // Environment + inverse-VP textures (M3 sky/fog; V3D-safe fs inputs).
        let small_tex = |label: &str, w: u32, h: u32| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        };
        // Twelve texels, of which `write_environment` owns 0..7. Texel 10 is
        // written by a buffer-to-texture copy from the normalisation uniform
        // (the CPU never learns those numbers — the GPU reduction produces
        // them) and texel 11 per frame; nothing writes both, deliberately.
        let env_tex = small_tex("environment", ENV_TEXELS, 1);
        let invvp_tex = small_tex("inverse vp", 4, 1);
        // Terrain material layers: 2 texels per layer × 4 (material.rs).
        let material_tex = small_tex("material", MATERIAL_TEXELS, 1);

        // Sun-depth shadow map: r32float color target sampled with
        // textureLoad — comparison samplers stay off the V3D risk list.
        let shadow_map = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow map"),
            size: wgpu::Extent3d {
                width: SHADOW_MAP_SIZE,
                height: SHADOW_MAP_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let shadow_depth = create_depth(&device, SHADOW_MAP_SIZE, SHADOW_MAP_SIZE);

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
        // 4×2 rgba32float: row 0 camera view-proj, row 1 sun view-proj.
        let mvp_tex = small_tex("view-proj", 4, 2);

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
        // Unfilterable float, always: every lookup in this engine is a
        // `textureLoad` at an integer texel, and comparison samplers are off
        // the V3D risk list entirely.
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
        // The physical sky's tables. Built before anything that reads them,
        // which by now is every shader that computes an ambient term.
        let sky_tables = sky_lut::SkyTables::new(&device);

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
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    // Both stages: the vertex shader reads the camera position
                    // out of the environment table for the wet-strand
                    // highlight (terrain.wgsl).
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                texture_entry(8, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let bind_group = make_bind_group(
            &device,
            &bgl,
            &uniform_buf,
            &norm_buf,
            &mvp_tex,
            &env_tex,
            &shadow_map,
            &material_tex,
            &hm_texture,
            &ridge_texture,
            sky_tables.skyview(),
        );

        // --- Index buffer (vertices are synthesized from vertex_index)
        let grid_n = grid_for(DEFAULT_HM_SIZE);
        let tri = grid_tris(grid_n);
        let tri_index_buf = make_index_buf(&device, &queue, "grid tris", &tri);

        // --- Pipelines
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("terrain"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("lattice.wgsl"),
                    include_str!("skyview.wgsl"),
                    include_str!("terrain.wgsl")
                )
                .into(),
            ),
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
                    format: DEPTH_FORMAT,
                    depth_write_enabled: true,
                    depth_compare: wgpu::CompareFunction::Greater,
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

        // --- Object mesh pipelines (scene mirror, M2) ---
        let mesh_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mesh"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(include_str!("skyview.wgsl"), include_str!("mesh.wgsl")).into(),
            ),
        });
        let mesh_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mesh bgl"),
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
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                texture_entry(4, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let mesh_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mesh layout"),
            bind_group_layouts: &[&mesh_bgl],
            push_constant_ranges: &[],
        });
        let make_mesh_pipeline = |transparent: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(if transparent { "mesh alpha" } else { "mesh" }),
                layout: Some(&mesh_layout),
                vertex: wgpu::VertexState {
                    module: &mesh_shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[wgpu::VertexBufferLayout {
                        array_stride: 24,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3],
                    }],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &mesh_shader,
                    entry_point: Some("fs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: transparent.then_some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: !transparent,
                    depth_compare: wgpu::CompareFunction::Greater,
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            })
        };
        let mesh_opaque = make_mesh_pipeline(false);
        let mesh_transparent = make_mesh_pipeline(true);

        // --- Water: the mesh bindings plus the heightmap it shades against.
        let water_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("water"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("lattice.wgsl"),
                    include_str!("skyview.wgsl"),
                    include_str!("water.wgsl")
                )
                .into(),
            ),
        });
        let water_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("water bgl"),
            entries: &[
                // The tint reaches the fragment stage here rather than through
                // an interstage slot, because water reads it as a flag (see
                // `object_color`) and not as a colour to interpolate.
                uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                texture_entry(1, wgpu::ShaderStages::VERTEX),
                texture_entry(2, wgpu::ShaderStages::FRAGMENT),
                texture_entry(3, wgpu::ShaderStages::FRAGMENT),
                texture_entry(4, wgpu::ShaderStages::FRAGMENT),
                texture_entry(5, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let water_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("water"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("water layout"),
                    bind_group_layouts: &[&water_bgl],
                    push_constant_ranges: &[],
                }),
            ),
            vertex: wgpu::VertexState {
                module: &water_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: 24,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3],
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &water_shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::Greater,
                stencil: wgpu::StencilState::default(),
                // **The water wins a tie with the ground it is standing on.**
                //
                // The beach terrace plans the strand as an apron measured *from
                // the waterline* — it meets the sea at exactly the sea's own
                // height, which is what makes the join stepless. The cost is a
                // band of ground that is coplanar with the water plane, and two
                // coplanar surfaces have no depth order: which one a pixel gets
                // is decided by however the two interpolations round, and that
                // changes with the camera. What it looks like is the sea
                // clipping over the sand from one angle and the sand clipping
                // over the sea from another, along the whole shoreline.
                //
                // Biasing the *comparison* is the right resolution rather than
                // separating the geometry. Sinking the apron below the plane
                // would move the coincidence rather than remove it, and it
                // would put a step at the waterline — the exact thing the
                // terrace exists to avoid. And the tie has a correct answer:
                // wherever this shader is still running the bed is *below* the
                // surface (it discards otherwise), so the water genuinely is in
                // front and losing the test is always wrong.
                //
                // Both terms, because the failure has both shapes. The constant
                // covers the flat apron seen from above; the slope term covers
                // the same apron seen at a grazing angle, where a pixel spans a
                // long way in depth and a fixed offset is nothing.
                // Signs follow reversed-Z: nearer is *greater*, so winning the
                // tie means biasing up, not down.
                bias: wgpu::DepthBiasState {
                    constant: 4,
                    slope_scale: 1.5,
                    clamp: 0.0,
                },
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let sky_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sky"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(include_str!("skyview.wgsl"), include_str!("sky.wgsl")).into(),
            ),
        });
        let tex_entry = |binding, visibility| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let sky_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sky bgl"),
            entries: &[
                tex_entry(0, wgpu::ShaderStages::VERTEX),
                tex_entry(1, wgpu::ShaderStages::FRAGMENT),
                tex_entry(2, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let sky_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sky"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("sky layout"),
                    bind_group_layouts: &[&sky_bgl],
                    push_constant_ranges: &[],
                }),
            ),
            vertex: wgpu::VertexState {
                module: &sky_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &sky_shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::Always,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });
        let sky_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sky bg"),
            layout: &sky_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(
                        &invvp_tex.create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(
                        &env_tex.create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(
                        &sky_tables
                            .skyview()
                            .create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
            ],
        });

        // --- Shadow pass pipelines (M3): render sun-view depth to r32float.
        // Separate (smaller) layouts: the shadow pass must not have the
        // shadow map itself bound while writing it.
        let terrain_shadow_bgl =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("terrain shadow bgl"),
                entries: &[
                    uniform_entry(0, wgpu::ShaderStages::VERTEX),
                    tex_entry(1, wgpu::ShaderStages::VERTEX),
                    uniform_entry(2, wgpu::ShaderStages::VERTEX),
                    tex_entry(3, wgpu::ShaderStages::VERTEX),
                ],
            });
        let mesh_shadow_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mesh shadow bgl"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::VERTEX),
                tex_entry(1, wgpu::ShaderStages::VERTEX),
            ],
        });
        let shadow_target = [Some(wgpu::ColorTargetState {
            format: wgpu::TextureFormat::R32Float,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })];
        // The sun's pass is *not* reversed. It projects orthographically, so
        // depth is already linear and there is nothing for reversed-Z to buy;
        // and `fs_shadow` writes the clip z straight into an r32float map that
        // both shading passes compare against, so flipping it here would mean
        // flipping those comparisons too, for nothing.
        let shadow_depth_state = wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: true,
            depth_compare: wgpu::CompareFunction::Less,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        };
        let terrain_shadow_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("terrain shadow"),
                layout: Some(
                    &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some("terrain shadow layout"),
                        bind_group_layouts: &[&terrain_shadow_bgl],
                        push_constant_ranges: &[],
                    }),
                ),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_shadow"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_shadow"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &shadow_target,
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(shadow_depth_state.clone()),
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            });
        let mesh_shadow_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mesh shadow"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("mesh shadow layout"),
                    bind_group_layouts: &[&mesh_shadow_bgl],
                    push_constant_ranges: &[],
                }),
            ),
            vertex: wgpu::VertexState {
                module: &mesh_shader,
                entry_point: Some("vs_shadow"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: 24,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3],
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &mesh_shader,
                entry_point: Some("fs_shadow"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &shadow_target,
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(shadow_depth_state),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });
        let terrain_shadow_bind_group = make_terrain_shadow_bind_group(
            &device,
            &terrain_shadow_bgl,
            &uniform_buf,
            &norm_buf,
            &mvp_tex,
            &hm_texture,
        );

        let mut meshes = HashMap::new();
        for kind in MeshKind::ALL {
            let data = MeshData::generate(kind);
            let vertex_buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("mesh vertices"),
                size: (data.vertices.len() * 4) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&vertex_buf, 0, bytemuck::cast_slice(&data.vertices));
            let index_buf = make_index_buf(&device, &queue, "mesh indices", &data.indices);
            meshes.insert(
                kind,
                GpuMesh {
                    vertex_buf,
                    index_buf,
                    index_count: data.indices.len() as u32,
                },
            );
        }

        let depth_view = create_depth(&device, width, height);

        let vegetation = veg::Vegetation::new(
            &device,
            &queue,
            format,
            &mvp_tex,
            &env_tex,
            &shadow_map,
            &hm_texture,
            &norm_buf,
            sky_tables.skyview(),
        );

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
            grid_cap: None,
            grid_n,
            tri_index_buf,
            tri_index_count: tri.len() as u32,
            wire_index: None,
            color_format: format,
            hm_texture,
            ridge_texture,
            sediment_bands: [0.55, 0.74, 0.08],
            water_level: -1.0,
            shore: 1.0,
            noise,
            depth_view,
            aspect: width as f32 / height as f32,
            mesh_bgl,
            mesh_opaque,
            mesh_transparent,
            water_bgl,
            water_pipeline,
            vegetation,
            sky_tables,
            terrain_generation: 0,
            meshes,
            object_draws: Vec::new(),
            terrain_cache: None,
            paint_cache: Vec::new(),
            paint_masks: Masks::blank(),
            terrain_visible: true,
            terrain_height_scale: HEIGHT_SCALE,
            selected: None,
            env_tex,
            material_tex,
            invvp_tex,
            sky_pipeline,
            sky_bind_group,
            shadow_map,
            shadow_depth,
            sun_dir: Vec3::new(0.55, 0.65, 0.3).normalize(),
            cloud_coverage: 0.28,
            cloud_scale: 1.0,
            cloud_softness: 0.25,
            terrain_shadow_pipeline,
            mesh_shadow_pipeline,
            terrain_shadow_bgl,
            terrain_shadow_bind_group,
            mesh_shadow_bgl,
            shadow_dirty: true,
        };
        renderer.write_environment(&Sky::default());
        renderer.write_material("verdant");
        renderer.regenerate(&NoiseParams::default(), DEFAULT_HM_SIZE);
        Ok(renderer)
    }

    /// Mirror the document scene into GPU state: regenerate/upload the
    /// terrain when its source changed, and rebuild the per-object draw
    /// list (transforms, colors, visibility). Cheap when nothing changed
    /// except transforms.
    pub fn sync_scene(&mut self, scene: &Scene) -> Result<(), String> {
        // --- Terrain: mirror the first visible terrain object.
        self.sediment_bands = [0.55, 0.74, 0.08];
        // Read before the terrain, because the material needs it: the shore is
        // painted by the *ground*, so the terrain shader has to know where the
        // waterline is even though it cannot see the water object.
        let sea = scene
            .objects
            .iter()
            .filter(|o| !o.hidden)
            .find_map(|o| match o.kind {
                // The plane's own transform counts. Dragging the water up with
                // the gizmo moved the surface and left the beach, the wet
                // strand and the vegetation cutoff at the old contour.
                ObjectKind::WaterPlane { level, shore } => Some(Sea {
                    level: level + o.transform.translation[1] / HEIGHT_SCALE.max(1e-3),
                    shore,
                }),
                _ => None,
            })
            .unwrap_or(Sea::DRY)
            .sanitized();
        self.water_level = sea.level;
        self.shore = sea.shore;
        let terrain = scene
            .objects
            .iter()
            .find(|o| !o.hidden && matches!(o.kind, ObjectKind::Terrain { .. }));
        self.terrain_visible = terrain.is_some();
        // Reset rather than retain: water level and object placement are
        // expressed in terrain-height units, and the picker falls back to this
        // same constant when no terrain is visible. Keeping the hidden
        // terrain's scale would draw water at one height and pick it at another.
        self.terrain_height_scale = HEIGHT_SCALE;
        if let Some(obj) = terrain {
            let ObjectKind::Terrain {
                source,
                size,
                height_scale,
                material,
                strata,
                erosion,
                vegetation,
                thermal_passes,
                hydraulic_passes,
                paint,
            } = &obj.kind
            else {
                unreachable!()
            };
            self.write_material(material);
            self.terrain_height_scale = *height_scale;
            // norm.w = height scale. The vegetation vertex stage reads this
            // uniform to put a plant on the ground, and a storage buffer is
            // not reachable from a vertex stage in compatibility mode.
            self.queue
                .write_buffer(&self.norm_buf, 12, bytemuck::cast_slice(&[*height_scale]));
            let thermal = (*thermal_passes).min(MAX_SIM_PASSES);
            let hydraulic = (*hydraulic_passes).min(MAX_SIM_PASSES);
            // The water level is in the key because the beach pass is part of
            // the chain: moving the water re-planes the strand, which is the
            // whole point of a beach that belongs to the land. Quantised, so a
            // slider drag is a handful of rebuilds rather than one per frame.
            let water_key = (
                (self.water_level * 4096.0) as i32,
                (self.shore * 4096.0) as i32,
            );
            let cache_key = (
                source.clone(),
                *size,
                *strata,
                *erosion,
                thermal,
                hydraulic,
                water_key,
                paint.clone(),
            );
            if self.terrain_cache.as_ref() != Some(&cache_key) {
                // Everything downstream of the generator is non-destructive:
                // the whole chain re-runs over a freshly generated base every
                // time any part of the key changes, so dragging a slider
                // re-derives the terrain instead of compounding on it.
                let seed = match source {
                    TerrainSource::Procedural(params) => {
                        self.regenerate(params, *size);
                        params.seed
                    }
                    TerrainSource::ImportedPng { base64 } => {
                        let bytes = burysu_core::io::base64_decode(base64)
                            .ok_or_else(|| "invalid base64 heightmap".to_string())?;
                        let hm = Heightmap::from_png(&bytes)?;
                        self.import_heightmap(&hm)?;
                        0
                    }
                };
                // Re-rasterize only if the strokes actually changed — the key
                // above re-runs this whole block for a slider too.
                if self.paint_cache != *paint {
                    self.paint_masks = burysu_core::paint::rasterize(paint);
                    self.paint_cache = paint.clone();
                }
                self.noise.upload_paint(&self.queue, &self.paint_masks);
                // Height comes first, before the bedding and the gullies, so
                // the benches follow the shape that was drawn and the gullies
                // cut down into it. A raised ridge should be weathered by
                // everything below it — that is what makes it read as part of
                // the landscape rather than as something dropped on it.
                //
                // Relief is the opposite case and runs last, below. It is about
                // *fine detail*, and the filter's whole job is to put fine
                // detail there — so softening the base and then running the
                // filter regenerated exactly what had just been removed, and
                // the brush looked like it did nothing at all.
                if self.paint_masks.has(0) {
                    self.noise.paint_ground(&self.device, &self.queue);
                }
                // One pass carries both the bedding and the gullies, and
                // either one alone is reason to run it: the strata operator
                // shapes the input the filter then cuts into.
                if erosion.is_some() || strata.is_some() {
                    self.apply_erosion_filter(
                        &erosion.unwrap_or(ErosionFilter::off()),
                        &strata.unwrap_or(Strata {
                            amount: 0.0,
                            ..Strata::default()
                        }),
                        seed,
                    );
                }
                // Talus relaxation before transport: thermal decides where the
                // loose material is, hydraulic decides where it goes.
                if thermal > 0 {
                    self.erode(ErosionKind::Thermal, thermal);
                }
                if hydraulic > 0 {
                    self.erode(ErosionKind::Hydraulic, hydraulic);
                }
                // Relief, on the finished ground: soften takes the gullies
                // down, sharpen deepens them. Before the beach, so the strand
                // is still planed out of whatever the brush left.
                if self.paint_masks.has(1) {
                    self.noise.paint_smooth(&self.device, &self.queue);
                }
                // Last, so the strand is planed out of the finished ground
                // rather than being cut and then re-gullied.
                self.beach();
                self.terrain_cache = Some(cache_key);
            }
            self.sediment_bands = erosion.map_or([0.55, 0.74, 0.08], |e| {
                let e = e.sanitized();
                [e.treeline, e.snowline, e.blend]
            });

            // The scatter. Placement runs on the GPU off the finished heights,
            // so all the document carries is how much and how big; what grows
            // and where comes from the material and the ground.
            match vegetation {
                Some(v) => {
                    let v = v.sanitized();
                    // Nothing grows below the waterline. The level is in the
                    // same normalized units the placement kernel works in.
                    let water = self.water_level;
                    self.vegetation.place(
                        &self.device,
                        &self.queue,
                        &self.norm_buf,
                        veg::PlacementKey {
                            terrain_generation: self.terrain_generation,
                            density: v.density,
                            scale: v.scale,
                            water_level: water,
                            bare_flats: v.bare_flats,
                            steep_limit: v.steep_limit,
                            shore: self.shore,
                            mix: veg::mix_for(material),
                            windows: veg::windows_for(material),
                        },
                        *size,
                        *height_scale,
                        seed_of(source),
                    );
                }
                None => self.vegetation.clear(),
            }
        }
        if terrain.is_none() {
            self.vegetation.clear();
        }
        // After the terrain, which is where the sediment opacity comes from.
        self.write_environment(&scene.sky);

        // --- Everything else becomes an ObjectDraw, into pooled slots.
        //
        // `sync_scene` runs on every document change — every slider tick,
        // every selection, every nudge. Rebuilding the list used to allocate a
        // texture, a uniform buffer and two bind groups per visible object
        // each time and drop the previous set, so a slider drag put a few
        // hundred short-lived GPU objects through the allocator per second for
        // no change in what was drawn. Nothing in a slot depends on the object
        // occupying it, so slots are reused and only their contents rewritten.
        let mut slot = 0usize;
        for obj in scene.objects.iter().filter(|o| !o.hidden) {
            let Some(mesh) = MeshKind::for_object(&obj.kind) else {
                continue;
            };
            let water = matches!(obj.kind, ObjectKind::WaterPlane { .. });
            let mut color = object_color(&obj.kind);
            if self.selected == Some(obj.id) {
                // Selection tint: push toward white, keep water translucent.
                for c in color[..3].iter_mut() {
                    *c = (*c + 0.35).min(1.0);
                }
                // …except on water, whose shader decides its own colour from
                // depth and sky and never reads the tint. It reads the alpha
                // instead: above 0.6 means selected (water.wgsl).
                if water {
                    color[3] = 0.75;
                }
            }
            let (base_scale, extra_translation) = obj.kind.placement(self.terrain_height_scale);
            let t = &obj.transform;
            let model = Mat4::from_scale_rotation_translation(
                Vec3::from(t.scale) * Vec3::from(base_scale),
                Quat::from_euler(EulerRot::XYZ, t.rotation[0], t.rotation[1], t.rotation[2]),
                Vec3::from(t.translation) + Vec3::from(extra_translation),
            );

            if slot == self.object_draws.len() {
                let draw = self.new_object_slot();
                self.object_draws.push(draw);
            }
            let draw = &self.object_draws[slot];
            write_matrix_row(&self.queue, &draw.mats_tex, 1, &model);
            self.queue
                .write_buffer(&draw.color_buf, 0, bytemuck::cast_slice(&color));
            let draw = &mut self.object_draws[slot];
            draw.mesh = mesh;
            draw.model = model;
            draw.transparent = color[3] < 1.0;
            draw.water = water;
            slot += 1;
        }
        self.object_draws.truncate(slot);
        self.shadow_dirty = true;
        Ok(())
    }

    /// The water pipeline's bindings for one pooled slot. Split out because
    /// the heightmap texture is *replaced* when the terrain changes size, and
    /// a bind group that names the old one keeps a dead texture alive and
    /// shades the lake against a heightmap nobody is looking at.
    fn make_water_bind_group(
        &self,
        mats_tex: &wgpu::Texture,
        color_buf: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        let mats_view = mats_tex.create_view(&wgpu::TextureViewDescriptor::default());
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("water bg"),
            layout: &self.water_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: color_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&mats_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(
                        &self
                            .env_tex
                            .create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(
                        &self
                            .shadow_map
                            .create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(
                        &self
                            .hm_texture
                            .create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(
                        &self
                            .sky_tables
                            .skyview()
                            .create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
            ],
        })
    }

    /// A fresh pooled object slot: the per-object matrix texture, the colour
    /// uniform, and the two bind groups that read them. Everything else these
    /// bind groups reference — the environment table, the shadow map — is
    /// created once for the renderer's lifetime, which is what makes a slot
    /// reusable by any object.
    fn new_object_slot(&self) -> ObjectDraw {
        let mats_tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("object mats"),
            size: wgpu::Extent3d {
                width: 4,
                height: 3,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        let color_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("object color"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let view = mats_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let env_view = self
            .env_tex
            .create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("object bg"),
            layout: &self.mesh_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: color_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&env_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(
                        &self
                            .shadow_map
                            .create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(
                        &self
                            .sky_tables
                            .skyview()
                            .create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
            ],
        });
        let water_bind_group = self.make_water_bind_group(&mats_tex, &color_buf);
        let mats_view = mats_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let shadow_bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("object shadow bg"),
            layout: &self.mesh_shadow_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: color_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&mats_view),
                },
            ],
        });
        ObjectDraw {
            // Placeholders; the caller writes the real ones into the slot.
            mesh: MeshKind::Cube,
            model: Mat4::IDENTITY,
            mats_tex,
            color_buf,
            bind_group,
            water_bind_group,
            shadow_bind_group,
            transparent: false,
            water: false,
        }
    }

    pub fn heightmap_size(&self) -> u32 {
        self.noise.size()
    }

    /// Highlight an object (call `sync_scene` afterwards to apply the tint).
    pub fn set_selected(&mut self, selected: Option<burysu_core::ObjectId>) {
        self.selected = selected;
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

    /// Lay the erosion filter over the current heights and refresh the render
    /// texture. Unlike `erode`, this is *not* an edit the user snapshots — it
    /// is re-applied from the document's parameters after every regenerate,
    /// so undo is just the ordinary `SetKind` that changed them.
    pub fn apply_erosion_filter(&mut self, filter: &ErosionFilter, strata: &Strata, seed: u32) {
        self.noise
            .erosion_filter(&self.device, &self.queue, filter, strata, self.sea(), seed);
        self.sync_to_texture();
    }

    /// Run erosion on the GPU heights and refresh the render texture.
    /// The caller is responsible for snapshotting the result into the
    /// document (SetKind with an embedded PNG) to make it undoable.
    pub fn erode(&mut self, kind: ErosionKind, passes: u32) {
        self.noise.erode(&self.device, &self.queue, kind, passes);
        self.sync_to_texture();
    }

    /// Plane the strand flat against the current water level. See
    /// Where the water stands and how far its shore reaches, as the terrain
    /// passes want it.
    fn sea(&self) -> Sea {
        Sea {
            level: self.water_level,
            shore: self.shore,
        }
    }

    /// `noise.wgsl`'s `beach_main`; a no-op when the scene has no water.
    pub fn beach(&mut self) {
        self.noise.beach(&self.device, &self.queue, self.sea());
        self.sync_to_texture();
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
    ///
    /// Diagnostic-only note (branch diag/webgpu-flicker-trace): this used to
    /// fence on `minmax_buf` (terrain heights) alone, which said nothing
    /// about whether `write_environment`'s sky-LUT submissions (a
    /// completely different set of textures) had landed — fixed to await
    /// both earlier this investigation. A later full sweep (B10) found a
    /// third, independent unfenced submission: `Vegetation::place()`'s own
    /// `queue.submit()`, which this never covered either. Now awaits all
    /// three — every `queue.submit()` reachable from `sync_scene()`.
    ///
    /// One more layer to it: `self.noise.fence()` only proves `generate()`'s
    /// *own* compute chain (ending at `minmax_buf`) has landed — it says
    /// nothing about `sync_to_texture()`'s *separate* later submission that
    /// copies the result into `hm_texture`/`ridge_texture`/`norm_buf`, which
    /// is what the render pass actually samples. Dawn has no reason to
    /// barrier `hm_texture` just because an unrelated later read touched
    /// `minmax_buf` — fencing the wrong resource proves nothing about the
    /// right one. `terrain_texture_fence()` below reads the actual rendered
    /// textures instead.
    pub fn wait_idle(&self) -> impl std::future::Future<Output = ()> + 'static {
        let terrain = self.terrain_texture_fence();
        let sky = self.sky_tables.fence(&self.device, &self.queue);
        let veg = self.vegetation.fence(&self.device, &self.queue);
        async move {
            terrain.await;
            sky.await;
            veg.await;
        }
    }

    /// See the note on `wait_idle()`. Reads one texel each of `hm_texture`
    /// and `ridge_texture`, plus `norm_buf`, through a staging buffer — the
    /// exact resources `terrain.wgsl` samples, so a torn or not-yet-visible
    /// `sync_to_texture()` copy is the kind of dependency `map_async`'s
    /// completion signal genuinely proves, unlike an unrelated resource.
    fn terrain_texture_fence(&self) -> impl std::future::Future<Output = ()> + 'static {
        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("terrain texture fence"),
            size: 24,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("terrain texture fence"),
            });
        let one_texel = wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        };
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.hm_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: None,
                    rows_per_image: None,
                },
            },
            one_texel,
        );
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.ridge_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 4,
                    bytes_per_row: None,
                    rows_per_image: None,
                },
            },
            one_texel,
        );
        encoder.copy_buffer_to_buffer(&self.norm_buf, 0, &staging, 8, 16);
        self.queue.submit(Some(encoder.finish()));
        let (tx, rx) = futures_channel::oneshot::channel::<()>();
        staging.slice(..).map_async(wgpu::MapMode::Read, move |_| {
            let _ = tx.send(());
        });
        #[cfg(not(target_arch = "wasm32"))]
        self.device.poll(wgpu::Maintain::Wait);
        async move {
            let _ = rx.await;
        }
    }

    /// The format this renderer's pipelines write. Always sRGB, whichever
    /// presentation path is in use — see `present_format`.
    pub fn color_format(&self) -> wgpu::TextureFormat {
        self.color_format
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
        // The display grid follows the map (see `grid_for`), so a size change
        // is also a mesh change. Rebuilt here rather than per frame: the index
        // list is the one thing in the terrain path that is genuinely
        // expensive to make and never changes for any other reason.
        let grid_n = grid_for(size).min(self.grid_cap.unwrap_or(u32::MAX));
        if grid_n != self.grid_n {
            let tri = grid_tris(grid_n);
            self.tri_index_buf = make_index_buf(&self.device, &self.queue, "grid tris", &tri);
            self.tri_index_count = tri.len() as u32;
            // Stale for the new grid; rebuilt on demand if the wireframe is
            // ever asked for again.
            self.wire_index = None;
            self.grid_n = grid_n;
        }
        if size != self.noise.size() {
            self.noise.resize(&self.device, size);
            self.hm_texture = create_hm_texture(&self.device, size);
            self.ridge_texture = create_hm_texture(&self.device, size);
            self.bind_group = make_bind_group(
                &self.device,
                &self.bgl,
                &self.uniform_buf,
                &self.norm_buf,
                &self.mvp_tex,
                &self.env_tex,
                &self.shadow_map,
                &self.material_tex,
                &self.hm_texture,
                &self.ridge_texture,
                self.sky_tables.skyview(),
            );
            self.terrain_shadow_bind_group = make_terrain_shadow_bind_group(
                &self.device,
                &self.terrain_shadow_bgl,
                &self.uniform_buf,
                &self.norm_buf,
                &self.mvp_tex,
                &self.hm_texture,
            );
            self.vegetation.heightmap_changed(
                &self.device,
                &self.mvp_tex,
                &self.env_tex,
                &self.shadow_map,
                &self.hm_texture,
                &self.norm_buf,
                self.sky_tables.skyview(),
            );
            // The pooled water slots name the heightmap that just went away.
            for i in 0..self.object_draws.len() {
                let bg = self.make_water_bind_group(
                    &self.object_draws[i].mats_tex,
                    &self.object_draws[i].color_buf,
                );
                self.object_draws[i].water_bind_group = bg;
            }
        }
        // norm.z = heightmap texel size (min/max land via buffer copy below).
        self.queue
            .write_buffer(&self.norm_buf, 8, bytemuck::cast_slice(&[size as f32]));
    }

    /// Copy the freshly generated heights + min/max into what the render
    /// pipeline reads. GPU-to-GPU only; no readback.
    fn sync_to_texture(&mut self) {
        // Every height mutation ends here, and every one of them moves what
        // the sun map has to contain — and what the scatter is standing on.
        self.shadow_dirty = true;
        self.terrain_generation += 1;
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
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer: self.noise.ridge_buf(),
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(size * 4),
                    rows_per_image: Some(size),
                },
            },
            wgpu::TexelCopyTextureInfo {
                texture: &self.ridge_texture,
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

    /// Terrain material layers → 12×1 texture: 2 texels per layer (0–7), the
    /// beach and its rock detail (8), then the three sediment tones the
    /// erosion filter deposits in gully floors, lowland to alpine (9–11).
    ///
    /// The tones live here rather than in the environment table because they
    /// are palette data, and because the terrain's fragment stage is already
    /// allowed to bind this texture — the alternative was three more env
    /// texels plus the lines to select between them.
    fn write_material(&self, preset: &str) {
        let layers = burysu_core::material_layers(preset);
        let mut texels = [[0.0f32; 4]; MATERIAL_TEXELS as usize];
        for (i, l) in layers.iter().enumerate() {
            // Palettes are written in sRGB; the shaders work in linear light.
            // See burysu_core::color for why this is the only place it changes.
            let c = srgb_to_linear(l.color);
            texels[i * 2] = [c[0], c[1], c[2], 0.0];
            texels[i * 2 + 1] = [l.alt[0], l.alt[1], l.slope[0], l.slope[1]];
        }
        let b = srgb_to_linear(burysu_core::material_beach(preset));
        texels[8] = [b[0], b[1], b[2], burysu_core::material_rock_detail(preset)];
        for (i, tone) in burysu_core::material_sediment(preset).iter().enumerate() {
            let s = srgb_to_linear(*tone);
            texels[9 + i] = [s[0], s[1], s[2], 0.0];
        }
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.material_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&texels),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(MATERIAL_TEXELS * 16),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: MATERIAL_TEXELS,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
    }

    /// Environment texture — the one small table every shading stage reads.
    /// This function owns its layout; nothing else may claim a texel without
    /// adding it here:
    ///
    /// | texel | contents                                  | written |
    /// |-------|-------------------------------------------|---------|
    /// | 0     | sun direction xyz + intensity             | on sky change |
    /// | 1     | fog rgb + density                         | on sky change |
    /// | 2     | horizon rgb                               | on sky change |
    /// | 3     | zenith rgb                                | on sky change |
    /// | 4     | sun color rgb                             | on sky change |
    /// | 5     | time + cloud coverage / scale / softness  | **every frame** |
    /// | 6     | erosion treeline + water/terrain/scale    | on scene sync |
    /// | 7     | gamma-encode flag + snowline/blend/shore  | on scene sync |
    ///
    /// Texel 5 is rewritten by `write_frame_uniforms` on every frame, so
    /// anything else parked there is overwritten within a frame of being set.
    fn write_environment(&mut self, sky: &Sky) {
        self.shadow_dirty = true;
        // The physical sky follows the same sun and the same weather the
        // analytic one is described by: cloud coverage stands in for aerosol
        // density, which is what haze physically is.
        {
            let p = sky.palette();
            let sun = sky.sun_direction();
            self.sky_tables.update(
                &self.device,
                &self.queue,
                &sky_lut::Atmosphere {
                    sun_dir: sun,
                    sun_irradiance: p.sun_intensity,
                    haze: 0.4 + p.cloud_coverage * 3.0,
                    ozone: 1.0,
                    ground_albedo: 0.1,
                },
            );
        }
        let p = sky.palette();
        // Colours cross into linear here; intensities and densities are
        // already linear quantities and must not.
        let horizon = srgb_to_linear(p.horizon);
        let zenith = srgb_to_linear(p.zenith);
        let sun_color = srgb_to_linear(p.sun_color);
        let fog_color = srgb_to_linear(p.fog_color);
        let sun = sky.sun_direction();
        self.sun_dir = Vec3::from(sun).normalize_or(Vec3::Y);
        self.cloud_coverage = p.cloud_coverage;
        self.cloud_scale = p.cloud_scale;
        self.cloud_softness = p.cloud_softness;
        let texels: [[f32; 4]; 8] = [
            [sun[0], sun[1], sun[2], p.sun_intensity],
            [fog_color[0], fog_color[1], fog_color[2], p.fog_density],
            [horizon[0], horizon[1], horizon[2], 0.0],
            [zenith[0], zenith[1], zenith[2], 0.0],
            [sun_color[0], sun_color[1], sun_color[2], 0.0],
            // Texel 5 belongs to the per-frame write; whatever goes here is
            // replaced before the first draw.
            [0.0; 4],
            // The erosion filter's treeline comes from the terrain rather than
            // the sky, but it rides along: this is the only texture the terrain's
            // fragment stage is allowed to bind (see terrain.wgsl's layout
            // rules), and the two are written from the same sync. So does the
            // water level, which the material needs in order to know where its
            // beaches go — a shore is a fact about the *ground*, and the
            // terrain shader cannot see the water object.
            // b: whether a terrain is being drawn at all. The water shades
            // against the heightmap, and the heightmap outlives a hidden or
            // deleted terrain — so without this the sea keeps a mountain-shaped
            // hole in it long after the mountain is gone.
            // a: the terrain's height scale, so the fragment stage can turn a
            // normalized height difference into a world distance — which is
            // what it needs to know how much water stands over a submerged
            // fragment. It is in the vertex uniform too, but that block is not
            // visible to the fragment stage and making it so would break the
            // one-uniform-block rule the V3D findings are built on.
            [
                self.sediment_bands[0],
                self.water_level,
                if self.terrain_visible { 1.0 } else { 0.0 },
                self.terrain_height_scale,
            ],
            // r: whether the fragment stages must gamma-encode — see
            // `shader_must_encode`. Uniform across every draw in the frame.
            // g, b: the erosion filter's snowline and band blend width, which
            // ride along with the treeline in texel 6 for want of anywhere
            // cheaper to put them.
            // a: the shore width multiplier. The sand is painted by the
            // material, so the fragment stage has to be told how far it runs;
            // the terrace under it, the gullies kept out of it and the plants
            // kept off it are three other passes reading the same number.
            [
                if shader_must_encode(self.color_format) {
                    1.0
                } else {
                    0.0
                },
                self.sediment_bands[1],
                self.sediment_bands[2],
                self.shore,
            ],
        ];
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.env_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&texels),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(128),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 8,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
    }

    /// Build the wireframe index list the first time it is actually asked for.
    /// A no-op on every frame after that, and on every frame of a session that
    /// never presses the key — which is most of them.
    fn ensure_wire(&mut self, wireframe: bool) {
        if !wireframe || self.wire_index.is_some() {
            return;
        }
        let wire = grid_wires(self.grid_n);
        let buf = make_index_buf(&self.device, &self.queue, "grid wires", &wire);
        self.wire_index = Some((buf, wire.len() as u32));
    }

    fn write_frame_uniforms(&self, camera: &OrbitCamera, t: f32) {
        let uniforms = Uniforms {
            params: [self.grid_n as f32, EXTENT, self.terrain_height_scale, t],
        };
        self.queue
            .write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&uniforms));
        // Env texel 5 = [time, cloud coverage, scale, softness], per frame.
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.env_tex,
                mip_level: 0,
                origin: wgpu::Origin3d { x: 5, y: 0, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&[
                t,
                self.cloud_coverage,
                self.cloud_scale,
                self.cloud_softness,
            ]),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(16),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        // Env texel 11 = camera eye + the terrain's height scale. The water
        // shader needs the eye for its view vector and the scale to turn a
        // normalised heightmap sample into a world height; the fragment stage
        // reads only textures, so both ride here.
        let eye = camera.eye();
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.env_tex,
                mip_level: 0,
                origin: wgpu::Origin3d { x: 11, y: 0, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&[eye.x, eye.y, eye.z, self.terrain_height_scale]),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(16),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let vp = camera.view_proj(self.aspect);
        write_matrix_row(&self.queue, &self.mvp_tex, 0, &vp);
        write_matrix_row(&self.queue, &self.invvp_tex, 0, &vp.inverse());
        let sun_vp = sun_view_proj(self.sun_dir);
        write_matrix_row(&self.queue, &self.mvp_tex, 1, &sun_vp);
        // Per-object matrices: row 0 camera MVP, row 2 sun MVP.
        for draw in &self.object_draws {
            write_matrix_row(&self.queue, &draw.mats_tex, 0, &(vp * draw.model));
            write_matrix_row(&self.queue, &draw.mats_tex, 2, &(sun_vp * draw.model));
        }
    }

    /// Publish the heightmap's normalisation range into the environment table
    /// (texel 10), where a fragment stage can read it.
    ///
    /// It cannot simply be written: the min/max pair is produced by the GPU
    /// reduction and lands in `norm_buf` by a buffer-to-buffer copy, so the
    /// CPU has never seen the numbers. A 16-byte buffer-to-texture copy per
    /// frame is cheaper than a readback and cannot go stale.
    fn publish_norm(&self, encoder: &mut wgpu::CommandEncoder) {
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer: &self.norm_buf,
                // `None`, not 16: a *buffer-to-texture* row stride must be a
                // multiple of 256, which one rgba32float texel is not. The
                // field is only required when the copy has more than one row,
                // and this one never will.
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: None,
                    rows_per_image: None,
                },
            },
            wgpu::TexelCopyTextureInfo {
                texture: &self.env_tex,
                mip_level: 0,
                origin: wgpu::Origin3d { x: 10, y: 0, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
    }

    /// Sun-view depth prepass feeding `shadow_factor` in the main shaders.
    fn encode_shadow_pass(&self, encoder: &mut wgpu::CommandEncoder) {
        let view = self
            .shadow_map
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("shadow pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                resolve_target: None,
                ops: wgpu::Operations {
                    // 1.0 = "nothing between here and the sun".
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.shadow_depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        if self.terrain_visible {
            pass.set_pipeline(&self.terrain_shadow_pipeline);
            pass.set_bind_group(0, &self.terrain_shadow_bind_group, &[]);
            pass.set_index_buffer(self.tri_index_buf.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..self.tri_index_count, 0, 0..1);
        }
        let mut pipeline_set = false;
        for draw in self.object_draws.iter().filter(|d| !d.transparent) {
            if !pipeline_set {
                pass.set_pipeline(&self.mesh_shadow_pipeline);
                pipeline_set = true;
            }
            let mesh = &self.meshes[&draw.mesh];
            pass.set_bind_group(0, &draw.shadow_bind_group, &[]);
            pass.set_vertex_buffer(0, mesh.vertex_buf.slice(..));
            pass.set_index_buffer(mesh.index_buf.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..mesh.index_count, 0, 0..1);
        }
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
                    // Clear values live in the attachment's own space, so an
                    // sRGB target encodes this on write — it must be linear,
                    // like everything else the pipeline emits. This is the
                    // sRGB sky-blue it was authored as, converted once.
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.2462,
                        g: 0.3813,
                        b: 0.5647,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth_view,
                depth_ops: Some(wgpu::Operations {
                    // Reversed-Z: 0 is infinitely far, so that is what "nothing
                    // has been drawn here" means.
                    load: wgpu::LoadOp::Clear(0.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.sky_pipeline);
        pass.set_bind_group(0, &self.sky_bind_group, &[]);
        pass.draw(0..3, 0..1);
        if self.terrain_visible {
            pass.set_bind_group(0, &self.bind_group, &[]);
            if let (true, Some((buf, count))) = (wireframe, &self.wire_index) {
                pass.set_pipeline(&self.wire_pipeline);
                pass.set_index_buffer(buf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..*count, 0, 0..1);
            } else {
                pass.set_pipeline(&self.fill_pipeline);
                pass.set_index_buffer(self.tri_index_buf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..self.tri_index_count, 0, 0..1);
            }
        }
        // The scatter stands on the terrain, so it is drawn with it — after
        // the opaque ground and before anything translucent.
        if self.terrain_visible && !wireframe && self.vegetation.is_placed() {
            self.vegetation.draw(&mut pass);
        }
        // Scene objects: opaque first, then transparent (water) on top.
        for transparent in [false, true] {
            let pipeline = if transparent {
                &self.mesh_transparent
            } else {
                &self.mesh_opaque
            };
            let mut bound = None;
            for draw in self
                .object_draws
                .iter()
                .filter(|d| d.transparent == transparent)
            {
                // Water has its own pipeline: it shades against the terrain
                // underneath rather than lambert-lighting a flat tint, so it
                // binds the heightmap and reads its own colour out of depth.
                let (pipeline, bind_group) = if draw.water {
                    (&self.water_pipeline, &draw.water_bind_group)
                } else {
                    (pipeline, &draw.bind_group)
                };
                if bound != Some(draw.water) {
                    pass.set_pipeline(pipeline);
                    bound = Some(draw.water);
                }
                let mesh = &self.meshes[&draw.mesh];
                pass.set_bind_group(0, bind_group, &[]);
                pass.set_vertex_buffer(0, mesh.vertex_buf.slice(..));
                pass.set_index_buffer(mesh.index_buf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..mesh.index_count, 0, 0..1);
            }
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
        self.write_frame_uniforms(camera, t);
        self.ensure_wire(wireframe);
        let redraw_shadow = std::mem::take(&mut self.shadow_dirty);
        let Target::Surface(surface) = &self.target else {
            unreachable!("render() called on an offscreen renderer");
        };
        let frame = surface.get_current_texture()?;
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        self.publish_norm(&mut encoder);
        if redraw_shadow {
            self.encode_shadow_pass(&mut encoder);
        }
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
        self.ensure_wire(wireframe);
        let redraw_shadow = std::mem::take(&mut self.shadow_dirty);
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
        self.publish_norm(&mut encoder);
        if redraw_shadow {
            self.encode_shadow_pass(&mut encoder);
        }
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

/// Orthographic sun view-projection covering the scene footprint.
fn sun_view_proj(sun_dir: Vec3) -> Mat4 {
    let eye = sun_dir * 4.0;
    let up = if sun_dir.y.abs() > 0.95 {
        Vec3::Z
    } else {
        Vec3::Y
    };
    let view = Mat4::look_at_rh(eye, Vec3::ZERO, up);
    let proj = Mat4::orthographic_rh(-1.9, 1.9, -1.9, 1.9, 0.5, 8.0);
    proj * view
}

/// Write a 4-column matrix into one row of a 4×N rgba32float texture.
fn write_matrix_row(queue: &wgpu::Queue, tex: &wgpu::Texture, row: u32, mat: &Mat4) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: tex,
            mip_level: 0,
            origin: wgpu::Origin3d { x: 0, y: row, z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        bytemuck::cast_slice(&mat.to_cols_array()),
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

/// Viewport appearance per object kind: (rgba color, base scale, extra
/// translation). Alpha < 1 routes the draw through the blending pipeline.
/// Viewport color per object kind (placement geometry lives in
/// burysu-core `ObjectKind::placement` so picking always matches pixels).
/// Whether the shaders must gamma-encode their own output for this target.
///
/// The pipeline works in linear light, so something has to apply the sRGB
/// transfer function before the image is displayed. An `-srgb` format does it
/// in hardware on write, which is what the offscreen path gets by picking
/// `Rgba8UnormSrgb` outright.
///
/// A surface cannot have that. `getPreferredCanvasFormat` is specified to
/// return only `rgba8unorm` or `bgra8unorm` — there is no sRGB canvas format
/// in WebGPU at all — and the obvious workaround, configuring an sRGB *view*
/// of the same memory through `viewFormats`, is gated: the spec allows a view
/// whose format differs only in sRGB-ness **only when the device has
/// `core-features-and-limits`**, and compatibility mode is defined as having
/// no features at all. So on the Pi, the adapter that gates our releases, an
/// sRGB view fails validation — while passing on every core device we develop
/// against. That is the B5 shape again: correct where we look, broken where
/// we ship.
///
/// So the shader encodes instead, when and only when the target will not.
/// One branch on a value that is uniform across the whole draw.
pub fn shader_must_encode(target: wgpu::TextureFormat) -> bool {
    !target.is_srgb()
}

/// Object tint, converted to the linear light the mesh shader works in.
/// The literals stay sRGB so they read as the colours they name.
fn object_color(kind: &ObjectKind) -> [f32; 4] {
    let c = object_color_srgb(kind);
    let l = srgb_to_linear([c[0], c[1], c[2]]);
    [l[0], l[1], l[2], c[3]]
}

fn object_color_srgb(kind: &ObjectKind) -> [f32; 4] {
    match kind {
        ObjectKind::Terrain { .. } => unreachable!("terrain has its own pipeline"),
        ObjectKind::WaterPlane { .. } => [0.25, 0.45, 0.65, 0.55],
        ObjectKind::GroundPlane => [0.36, 0.40, 0.33, 1.0],
        ObjectKind::Sphere => [0.62, 0.56, 0.50, 1.0],
        ObjectKind::Cube => [0.56, 0.46, 0.40, 1.0],
        ObjectKind::Cylinder => [0.50, 0.52, 0.56, 1.0],
        ObjectKind::Cone => [0.56, 0.50, 0.44, 1.0],
        ObjectKind::Torus => [0.52, 0.46, 0.56, 1.0],
        ObjectKind::PointLight { color, .. } => [color[0], color[1], color[2], 1.0],
        ObjectKind::Camera { .. } => [0.35, 0.62, 0.72, 1.0],
    }
}

/// One wgpu device at a time in this process.
///
/// The test suites each build their own device per test, and creating several
/// concurrently from libtest's thread pool segfaults inside the driver —
/// intermittently, which is worse than reliably: the offscreen suite had a
/// standing one-run-in-two crash that read as flaky hardware. The tests have
/// no reason to overlap, so they don't.
pub fn gpu_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    // Not `unwrap`: a panicking test must fail on its own assertion rather
    // than poison every test that runs after it.
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// What a GPU test does when the machine has no adapter.
///
/// Returning quietly is right on a laptop with no working Vulkan install, and
/// wrong in CI: a suite where every test skips still reports success, so the
/// shaders can stop compiling — or stop matching their CPU references — and
/// the run stays green. Setting `BURYSU_REQUIRE_GPU` turns absence into a
/// failure, which is what `scripts/check.sh` does after it has satisfied
/// itself that an adapter should exist.
pub fn no_adapter(suite: &str) {
    if std::env::var("BURYSU_REQUIRE_GPU").is_ok_and(|v| !v.is_empty() && v != "0") {
        panic!(
            "{suite}: BURYSU_REQUIRE_GPU is set, but no GPU adapter was available — \
             the suite would have skipped silently"
        );
    }
    eprintln!("{suite}: no GPU adapter available, skipping");
}

/// The limits we ask for, which are the ones a WebGPU **compatibility mode**
/// adapter guarantees — not the ones a desktop adapter happens to offer.
///
/// `downlevel_defaults` allows 256 invocations per workgroup; the compatibility
/// mode default is 128, and so is the maximum for a single workgroup dimension.
/// Requesting the lower number costs nothing on a desktop and turns "this
/// shader would not have created a pipeline on the Pi" into a failure on the
/// machine we are developing on, which is the only place we would notice.
///
/// Requesting *less* than an adapter supports is always allowed, so this never
/// narrows where the app runs.
pub fn compat_limits() -> wgpu::Limits {
    wgpu::Limits {
        max_compute_invocations_per_workgroup: 128,
        max_compute_workgroup_size_x: 128,
        max_compute_workgroup_size_y: 128,
        ..wgpu::Limits::downlevel_defaults()
    }
}

/// The seed a terrain source implies, for anything that needs to re-roll with
/// it. An imported heightmap has none, and gets a constant — the point of a
/// seed is that changing it changes the picture, and importing a PNG twice has
/// to give the same scatter both times.
fn seed_of(source: &TerrainSource) -> u32 {
    match source {
        TerrainSource::Procedural(p) => p.seed,
        TerrainSource::ImportedPng { .. } => 0,
    }
}

/// Triangle-list and line-list index sets for an n×n vertex grid.
fn grid_tris(n: u32) -> Vec<u32> {
    let mut tri = Vec::with_capacity(((n - 1) * (n - 1) * 6) as usize);
    for z in 0..n - 1 {
        for x in 0..n - 1 {
            let i = z * n + x;
            tri.extend_from_slice(&[i, i + n, i + 1, i + 1, i + n, i + n + 1]);
        }
    }
    tri
}

fn grid_wires(n: u32) -> Vec<u32> {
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
        }
    }
    wire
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
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            // `Renderer::terrain_texture_fence` reads it back to prove
            // `sync_to_texture`'s copy has genuinely landed.
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

fn make_terrain_shadow_bind_group(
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
        label: Some("terrain shadow bg"),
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

#[allow(clippy::too_many_arguments)]
fn make_bind_group(
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    uniform_buf: &wgpu::Buffer,
    norm_buf: &wgpu::Buffer,
    mvp_tex: &wgpu::Texture,
    env_tex: &wgpu::Texture,
    shadow_map: &wgpu::Texture,
    material_tex: &wgpu::Texture,
    hm_texture: &wgpu::Texture,
    ridge_texture: &wgpu::Texture,
    skyview: &wgpu::Texture,
) -> wgpu::BindGroup {
    let material_view = material_tex.create_view(&wgpu::TextureViewDescriptor::default());
    let hm_view = hm_texture.create_view(&wgpu::TextureViewDescriptor::default());
    let ridge_view = ridge_texture.create_view(&wgpu::TextureViewDescriptor::default());
    let mvp_view = mvp_tex.create_view(&wgpu::TextureViewDescriptor::default());
    let env_view = env_tex.create_view(&wgpu::TextureViewDescriptor::default());
    let shadow_view = shadow_map.create_view(&wgpu::TextureViewDescriptor::default());
    let skyview_view = skyview.create_view(&wgpu::TextureViewDescriptor::default());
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
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(&env_view),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(&shadow_view),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(&material_view),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(&ridge_view),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: wgpu::BindingResource::TextureView(&skyview_view),
            },
        ],
    })
}

/// The depth format every pass shares.
///
/// **Float, because the camera passes run reversed-Z.** `depth24plus` is a
/// *minimum* guarantee, not a format: Dawn maps it onto whatever the backend
/// offers, so the browser and native wgpu need not agree about how many bits
/// the shoreline gets — which is consistent with the water/beach fight showing
/// up in the app and not in this crate's own harness. A float buffer takes that
/// variable out, and reversed-Z is only correct on one: the technique works by
/// spending the float's dense region near zero on the far distance, cancelling
/// the 1/z the projection put there.
pub(crate) const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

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
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

#[cfg(test)]
mod grid_tests {
    use super::*;

    /// The policy in one test: match the map, stop at the ceiling, and leave
    /// the default scene exactly where it was.
    #[test]
    fn the_grid_follows_the_map_up_to_the_ceiling() {
        assert_eq!(grid_for(DEFAULT_HM_SIZE), DEFAULT_HM_SIZE, "the default");
        assert_eq!(grid_for(64), 64, "a map coarser than the ceiling");
        assert_eq!(grid_for(512), 512, "the largest the Lab offers");
        assert_eq!(grid_for(1024), GRID_MAX, "capped, not followed");
        assert_eq!(grid_for(2048), GRID_MAX, "capped, not followed");
        // A degenerate map still yields a mesh that can be indexed.
        assert!(grid_for(0) >= 2 && grid_for(1) >= 2);
    }

    /// Both index lists describe the same lattice, so their sizes are fixed by
    /// its side. Worth pinning because the wireframe list is now built later
    /// than the fill list and from a separate function — two chances to build
    /// it for the wrong grid.
    #[test]
    fn the_two_index_lists_describe_the_same_lattice() {
        for n in [2u32, 3, 8, 64] {
            assert_eq!(grid_tris(n).len(), ((n - 1) * (n - 1) * 6) as usize);
            assert_eq!(grid_wires(n).len(), (2 * n * (n - 1) * 2) as usize);
            let last = n * n - 1;
            assert!(
                grid_tris(n).iter().all(|&i| i <= last),
                "{n}: tri index out of range"
            );
            assert!(
                grid_wires(n).iter().all(|&i| i <= last),
                "{n}: wire index out of range"
            );
        }
    }
}
