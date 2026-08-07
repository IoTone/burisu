//! GPU heightmap generation: the WGSL noise kernels plus the min/max
//! reduction that feeds normalization. Deliberately surface-free so native
//! tests can validate GPU output against the burysu-core CPU reference
//! without a window (FSD §7).

use burysu_core::paint::{
    Masks, CHANNELS, CHANNEL_LEN, GROUND_DEPTH, PAINT_RES, SMOOTH_PASSES, SMOOTH_RATE,
};
use burysu_core::{ErosionFilter, ErosionKind, NoiseKind, NoiseParams, Sea, Strata};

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
    shape: u32,
    land_amount: f32,
    land_radius: f32,
    land_warp: f32,
    _pad: f32,
}

/// Mirrors `Zone` in erosion.wgsl. Eight scalars, so the array stride is a
/// multiple of 16 under either side's layout rules.
#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct ZoneUniforms {
    on: u32,
    strength: f32,
    gully_weight: f32,
    slope_onset: f32,
    flat_guard: f32,
    sediment: f32,
    _pad0: f32,
    _pad1: f32,
}

impl From<&burysu_core::ErosionZone> for ZoneUniforms {
    fn from(z: &burysu_core::ErosionZone) -> Self {
        let s = z.shape;
        Self {
            on: u32::from(z.on),
            strength: s.strength,
            gully_weight: s.gully_weight,
            slope_onset: s.slope_onset,
            flat_guard: s.flat_guard,
            sediment: s.sediment,
            _pad0: 0.0,
            _pad1: 0.0,
        }
    }
}

/// Mirrors `FilterParams` in erosion.wgsl.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct FilterUniforms {
    size: u32,
    seed: u32,
    /// Filled on the GPU from the reduction buffer, not by the host. Two
    /// scalars rather than a `vec2f`, so there is no alignment rule for the
    /// two sides to disagree about; the copy lands at `range_lo`.
    range_lo: f32,
    range_hi: f32,
    /// Both derived from `scale`, which is shared by the whole map — see
    /// `ErosionFilter::scale` for why it could not be per band.
    octaves: u32,
    stencil: u32,
    scale: f32,
    detail: f32,
    rounding: f32,
    treeline: f32,
    snowline: f32,
    blend: f32,
    strata_amount: f32,
    strata_steps: f32,
    strata_tilt: f32,
    /// Normalized height of the water, or −1 for a dry scene.
    ///
    /// This sits in what was a pad word, which is why the struct did not change
    /// size. `zones` has to start on a 16-byte boundary and there are sixteen
    /// scalars above it — adding or removing one without keeping the count a
    /// multiple of four puts `zones` at a different offset on each side, and
    /// the parity suite reports that as a large height difference rather than
    /// as a layout error.
    water_level: f32,
    /// Shore width, as a multiple of the built-in beach band — see
    /// `ObjectKind::WaterPlane::shore`. It brought three pad words with it: the
    /// scalar count above `zones` has to stay a multiple of four (below), and
    /// there was no free slot left to take.
    shore: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
    zones: [ZoneUniforms; 3],
}

/// The filter's whole parameter buffer — a fixed-size header. The erosion
/// filter does not read the painted masks (ADR 0003), so nothing has to ride in
/// its tail to dodge compatibility mode's four-storage-buffer limit.
const FILTER_HEADER_BYTES: u64 = std::mem::size_of::<FilterUniforms>() as u64;

// `zones` must start on a 16-byte boundary or the two sides disagree about
// where the per-region settings are, and the parity suite reports that as a
// large height difference rather than as a layout error — which has now caught
// two separate edits to this struct.
//
// Both halves are pinned, because they fail differently. Changing the scalar
// *count* changes the size, and wgpu's minimum-binding-size validation
// happens to reject that. *Reordering* keeps the size the same and sails
// through validation, so only the offset check sees it.
const _: () = assert!(
    std::mem::offset_of!(FilterUniforms, zones) == 80,
    "FilterUniforms::zones is no longer on a 16-byte boundary — the WGSL will \
     read the per-region settings from the wrong place"
);
const _: () = assert!(
    std::mem::size_of::<FilterUniforms>() == 176,
    "FilterUniforms changed size — erosion.wgsl's FilterParams must match"
);
/// Both painted channels, read by the kernels in noise.wgsl.
const PAINT_MASK_BYTES: u64 = CHANNELS as u64 * CHANNEL_LEN as u64 * 4;

// Both shaders hard-code the mask resolution, because a runtime-sized array
// still needs a constant stride to index a channel with.
const _: () = assert!(
    PAINT_RES == 512,
    "PAINT_RES changed; update the `PAINT_RES` consts in noise.wgsl and erosion.wgsl"
);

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
    // --- erosion + brush (M3) ---
    erode_pipeline: wgpu::ComputePipeline,
    beach_pipeline: wgpu::ComputePipeline,
    beach_bgl: wgpu::BindGroupLayout,
    beach_bg: wgpu::BindGroup,
    erode_bgl: wgpu::BindGroupLayout,
    ep_buf: wgpu::Buffer,
    // --- painted masks ---
    ground_pipeline: wgpu::ComputePipeline,
    smooth_pipeline: wgpu::ComputePipeline,
    ground_bgl: wgpu::BindGroupLayout,
    smooth_bgl: wgpu::BindGroupLayout,
    pp_buf: wgpu::Buffer,
    /// The ground and smooth channels. The band channels live in `fp_buf`.
    paint_mask_buf: wgpu::Buffer,
    ground_bg: wgpu::BindGroup,
    smooth_bg: wgpu::BindGroup,
    /// Whether the band masks in `fp_buf`'s tail hold anything. Cached rather
    /// than recomputed because the filter's header carries it to the kernel.
    /// Ping-pong partner of `heights_buf` for erosion passes.
    heights_b: wgpu::Buffer,
    erode_ab: wgpu::BindGroup,
    erode_ba: wgpu::BindGroup,
    // --- erosion filter ---
    filter_pipeline: wgpu::ComputePipeline,
    filter_bgl: wgpu::BindGroupLayout,
    fp_buf: wgpu::Buffer,
    ridge_buf: wgpu::Buffer,
    filter_bg: wgpu::BindGroup,
}

/// The erode/beach parameter block. A storage buffer, not a uniform: V3D
/// misreads uniform-struct members past the first 16-byte slot in compute
/// stages (pi5-findings.md, diag t25).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Ep {
    size: u32,
    mode: u32,
    _a: u32,
    _b: u32,
    talus: f32,
    rate: f32,
    /// Normalized water level for the beach pass; negative means no water.
    water: f32,
    /// Shore width, as a multiple of the built-in beach band. The terrace is
    /// the *geometry* half of the shore — widen the sand without widening the
    /// apron it lies on and the material paints a stripe across a hillside,
    /// which is the exact failure `terrace` was written to remove.
    shore: f32,
}

impl NoiseGen {
    pub fn new(device: &wgpu::Device, size: u32) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("noise"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(include_str!("lattice.wgsl"), include_str!("noise.wgsl")).into(),
            ),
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

        // --- erosion + brush (M3) ---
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
        let erode_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("erode bgl"),
            entries: &[
                storage_entry(3, true),
                storage_entry(4, true),
                storage_entry(5, false),
            ],
        });
        // Ground paint: the heights in place, the reduced range it scales
        // itself against, its parameters, and the mask. Four, which is the
        // compat-mode ceiling.
        let ground_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ground paint bgl"),
            entries: &[
                storage_entry(1, false),
                storage_entry(2, false),
                storage_entry(6, true),
                storage_entry(7, true),
            ],
        });
        // Smoothing reads a neighbourhood, so it borrows the erosion
        // ping-pong pair rather than working in place.
        let smooth_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("smooth paint bgl"),
            entries: &[
                storage_entry(4, true),
                storage_entry(5, false),
                storage_entry(6, true),
                storage_entry(7, true),
            ],
        });
        // Heights in place, the reduced range, and the erode params block —
        // three storage buffers, inside compatibility mode's limit of four per
        // compute stage.
        let beach_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("beach bgl"),
            entries: &[
                storage_entry(1, false),
                storage_entry(2, false),
                storage_entry(3, true),
            ],
        });
        let erode_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("erode layout"),
            bind_group_layouts: &[&erode_bgl],
            push_constant_ranges: &[],
        });
        let erode_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("erode"),
            layout: Some(&erode_layout),
            module: &shader,
            entry_point: Some("erode_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        // Shares the erode *params* buffer; its own tiny layout, because no
        // existing one names the heights and the range together.
        let beach_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("beach terrace"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("beach layout"),
                    bind_group_layouts: &[&beach_bgl],
                    push_constant_ranges: &[],
                }),
            ),
            module: &shader,
            entry_point: Some("beach_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let paint_pipeline = |label: &str, entry: &str, bgl: &wgpu::BindGroupLayout| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(
                    &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some(label),
                        bind_group_layouts: &[bgl],
                        push_constant_ranges: &[],
                    }),
                ),
                module: &shader,
                entry_point: Some(entry),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            })
        };
        let ground_pipeline = paint_pipeline("ground paint", "ground_main", &ground_bgl);
        let smooth_pipeline = paint_pipeline("smooth paint", "smooth_main", &smooth_bgl);
        let small_storage = |label: &str| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: 32,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let ep_buf = small_storage("erode params");
        let pp_buf = small_storage("paint params");
        let paint_mask_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("paint mask (ground, smooth)"),
            size: PAINT_MASK_BYTES,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // --- erosion filter: its own module (sharing the lattice hash) and
        // its own bind group, reading the reduced range so it knows where the
        // peaks and valleys are.
        let filter_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("erosion filter"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(include_str!("lattice.wgsl"), include_str!("erosion.wgsl")).into(),
            ),
        });
        let filter_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("erosion filter bgl"),
            entries: &[
                storage_entry(0, true),
                storage_entry(1, true),
                storage_entry(2, false),
                storage_entry(3, false),
            ],
        });
        let filter_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("erosion filter"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("erosion filter layout"),
                    bind_group_layouts: &[&filter_bgl],
                    push_constant_ranges: &[],
                }),
            ),
            module: &filter_shader,
            entry_point: Some("erosion_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let fp_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("erosion filter params"),
            size: FILTER_HEADER_BYTES,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let heights_b = Self::scratch_buffer(device, size);
        let ridge_buf = Self::ridge_buffer(device, size);
        let filter_bg = Self::make_filter_group(
            device,
            &filter_bgl,
            &fp_buf,
            &heights_buf,
            &heights_b,
            &ridge_buf,
        );
        let beach_bg =
            Self::make_beach_group(device, &beach_bgl, &heights_buf, &minmax_buf, &ep_buf);
        let (erode_ab, erode_ba) =
            Self::make_erode_groups(device, &erode_bgl, &ep_buf, &heights_buf, &heights_b);
        let (ground_bg, smooth_bg) = Self::make_paint_groups(
            device,
            &ground_bgl,
            &smooth_bgl,
            &pp_buf,
            &paint_mask_buf,
            &heights_buf,
            &minmax_buf,
            &heights_b,
        );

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
            erode_pipeline,
            beach_bg,
            beach_bgl,
            beach_pipeline,
            erode_bgl,
            ep_buf,
            ground_pipeline,
            smooth_pipeline,
            ground_bgl,
            smooth_bgl,
            pp_buf,
            paint_mask_buf,
            ground_bg,
            smooth_bg,
            heights_b,
            erode_ab,
            erode_ba,
            filter_pipeline,
            filter_bgl,
            fp_buf,
            ridge_buf,
            filter_bg,
        }
    }

    /// Ridge map companion to the heights buffer (−1 crease … +1 ridge).
    fn ridge_buffer(device: &wgpu::Device, size: u32) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ridge map"),
            size: (size as u64 * size as u64) * 4,
            // COPY_DST so a filter with nothing to carve can clear it — see
            // the zero-strength path in `erosion_filter`.
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// The ridge map from the last filter run, or zeros if the last run had no
    /// strength. Unread when the terrain has no erosion filter at all — the
    /// material's sediment opacity is zero then, so nothing samples it.
    pub fn ridge_buf(&self) -> &wgpu::Buffer {
        &self.ridge_buf
    }

    fn make_filter_group(
        device: &wgpu::Device,
        bgl: &wgpu::BindGroupLayout,
        params: &wgpu::Buffer,
        src: &wgpu::Buffer,
        dst: &wgpu::Buffer,
        ridge: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("erosion filter bg"),
            layout: bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: src.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: dst.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: ridge.as_entire_binding(),
                },
            ],
        })
    }

    fn make_beach_group(
        device: &wgpu::Device,
        bgl: &wgpu::BindGroupLayout,
        heights: &wgpu::Buffer,
        minmax: &wgpu::Buffer,
        ep: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("beach bg"),
            layout: bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: heights.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: minmax.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: ep.as_entire_binding(),
                },
            ],
        })
    }

    fn scratch_buffer(device: &wgpu::Device, size: u32) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("heights scratch"),
            size: (size as u64 * size as u64) * 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn make_erode_groups(
        device: &wgpu::Device,
        erode_bgl: &wgpu::BindGroupLayout,
        ep_buf: &wgpu::Buffer,
        heights_a: &wgpu::Buffer,
        heights_b: &wgpu::Buffer,
    ) -> (wgpu::BindGroup, wgpu::BindGroup) {
        let erode_group = |src: &wgpu::Buffer, dst: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("erode bg"),
                layout: erode_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: ep_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: src.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: dst.as_entire_binding(),
                    },
                ],
            })
        };
        (
            erode_group(heights_a, heights_b),
            erode_group(heights_b, heights_a),
        )
    }

    /// The two paint groups. Ground writes the heights in place and reads the
    /// reduced range to scale itself; smoothing borrows the erosion ping-pong
    /// pair, because a 3×3 average cannot run in place.
    #[allow(clippy::too_many_arguments)]
    fn make_paint_groups(
        device: &wgpu::Device,
        ground_bgl: &wgpu::BindGroupLayout,
        smooth_bgl: &wgpu::BindGroupLayout,
        pp_buf: &wgpu::Buffer,
        mask_buf: &wgpu::Buffer,
        heights_a: &wgpu::Buffer,
        minmax: &wgpu::Buffer,
        heights_b: &wgpu::Buffer,
    ) -> (wgpu::BindGroup, wgpu::BindGroup) {
        fn entry(binding: u32, buf: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry {
                binding,
                resource: buf.as_entire_binding(),
            }
        }
        let ground = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ground paint bg"),
            layout: ground_bgl,
            entries: &[
                entry(1, heights_a),
                entry(2, minmax),
                entry(6, pp_buf),
                entry(7, mask_buf),
            ],
        });
        let smooth = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("smooth paint bg"),
            layout: smooth_bgl,
            entries: &[
                entry(4, heights_a),
                entry(5, heights_b),
                entry(6, pp_buf),
                entry(7, mask_buf),
            ],
        });
        (ground, smooth)
    }

    /// Run `passes` erosion relaxation passes (mirrors `erode_reference`),
    /// then refresh min/max. Ends with results in `heights_buf`.
    pub fn erode(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        kind: ErosionKind,
        passes: u32,
    ) {
        let (mode, rate) = match kind {
            ErosionKind::Thermal => (0, burysu_core::terrain::EROSION_RATE_THERMAL),
            ErosionKind::Hydraulic => (1, burysu_core::terrain::EROSION_RATE_HYDRAULIC),
        };
        queue.write_buffer(
            &self.ep_buf,
            0,
            bytemuck::bytes_of(&Ep {
                size: self.size,
                mode,
                _a: 0,
                _b: 0,
                talus: burysu_core::terrain::talus_for(self.size),
                rate,
                water: -1.0,
                shore: 1.0,
            }),
        );
        let groups = self.size.div_ceil(8);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("erode"),
        });
        // Diagnostic-only (branch diag/webgpu-flicker-trace): each ping-pong
        // iteration reads the buffer the previous one wrote — same missing-
        // barrier risk as generate()'s chain (see the comment there), and
        // more exposed since it repeats `passes` times. One pass per
        // iteration instead of one shared pass with `passes` dispatches.
        for i in 0..passes {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("erode pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.erode_pipeline);
            pass.set_bind_group(
                0,
                if i % 2 == 0 {
                    &self.erode_ab
                } else {
                    &self.erode_ba
                },
                &[],
            );
            pass.dispatch_workgroups(groups, groups, 1);
        }
        if passes % 2 == 1 {
            // Odd pass count ends in the scratch buffer; copy it home.
            encoder.copy_buffer_to_buffer(
                &self.heights_b,
                0,
                &self.heights_buf,
                0,
                self.heights_buf.size(),
            );
        }
        self.encode_reduce(&mut encoder);
        queue.submit(Some(encoder.finish()));
    }

    /// Plane the beach flat.
    ///
    /// The last thing the terrain chain does, and the only step that needs to
    /// know where the water is. `water` is in normalized height units, or
    /// negative when the scene has no water — in which case this is a dispatch
    /// that returns immediately rather than a branch on the CPU, because the
    /// alternative is a second cache key for "was there water last time".
    ///
    /// In place on the heights buffer, so the shoreline the terrain draws, the
    /// shoreline the water shades against, the one the scatter avoids and the
    /// one the picker reports are all the same shoreline.
    pub fn beach(&self, device: &wgpu::Device, queue: &wgpu::Queue, sea: Sea) {
        let sea = sea.sanitized();
        queue.write_buffer(
            &self.ep_buf,
            0,
            bytemuck::bytes_of(&Ep {
                size: self.size,
                mode: 0,
                _a: 0,
                _b: 0,
                talus: 0.0,
                rate: 0.0,
                water: sea.level,
                shore: sea.shore,
            }),
        );
        let groups = self.size.div_ceil(8);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("beach"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("beach pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.beach_pipeline);
            pass.set_bind_group(0, &self.beach_bg, &[]);
            pass.dispatch_workgroups(groups, groups, 1);
        }
        // The terrace only ever lowers ground, so the range can move.
        self.encode_reduce(&mut encoder);
        queue.submit(Some(encoder.finish()));
    }

    /// Run the erosion filter over the heights buffer once: gullies and
    /// ridges laid on top of whatever is already there (see
    /// `burysu_core::erosion`). Reads the reduced (min, max) pair, so the
    /// caller must have generated or uploaded heights first; leaves the result
    /// in `heights_buf` with min/max refreshed.
    pub fn erosion_filter(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        params: &ErosionFilter,
        strata: &Strata,
        // Where the water stands and how far its shore reaches. The regions
        // band on altitude *above the waterline*, as the material and the
        // plant scatter already do, and the strand is ground the filter
        // refuses to cut.
        sea: Sea,
        seed: u32,
    ) {
        let p = params.sanitized();
        let sea = sea.sanitized();
        let st = strata.sanitized();
        // The pass carries two operators now — the bedding and the gullies —
        // and either one alone is reason to run it.
        if p.is_off() && st.is_off() {
            // No gullies means no ridge map. Returning without saying so would
            // leave the previous run's ridges in the buffer, and the material
            // would keep painting sediment down gullies that are no longer
            // there — visible the moment the strength slider reaches zero.
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("erosion filter (off)"),
            });
            encoder.clear_buffer(&self.ridge_buf, 0, None);
            queue.submit(Some(encoder.finish()));
            return;
        }
        queue.write_buffer(
            &self.fp_buf,
            0,
            bytemuck::bytes_of(&FilterUniforms {
                size: self.size,
                seed,
                range_lo: 0.0,
                range_hi: 1.0,
                octaves: burysu_core::erosion::effective_octaves(self.size, p.scale),
                stencil: burysu_core::erosion::stencil_radius(self.size, p.scale),
                scale: p.scale,
                detail: p.detail,
                rounding: p.rounding,
                treeline: p.treeline,
                snowline: p.snowline,
                blend: p.blend,
                strata_amount: st.amount,
                strata_steps: st.steps,
                strata_tilt: st.tilt,
                water_level: sea.level,
                shore: sea.shore,
                _pad0: 0.0,
                _pad1: 0.0,
                _pad2: 0.0,
                zones: std::array::from_fn(|b| (&p.zones[b]).into()),
            }),
        );
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("erosion filter"),
        });
        // The reduced range lands in the params struct's tail on the GPU, so
        // the kernel can normalize without a readback and without spending a
        // fifth storage binding (compat mode allows four).
        encoder.copy_buffer_to_buffer(
            &self.minmax_buf,
            0,
            &self.fp_buf,
            std::mem::offset_of!(FilterUniforms, range_lo) as u64,
            8,
        );
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("erosion filter pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.filter_pipeline);
            pass.set_bind_group(0, &self.filter_bg, &[]);
            let groups = self.size.div_ceil(8);
            pass.dispatch_workgroups(groups, groups, 1);
        }
        // The kernel reads the whole neighbourhood, so it can't write in
        // place; bring the result home.
        encoder.copy_buffer_to_buffer(
            &self.heights_b,
            0,
            &self.heights_buf,
            0,
            self.heights_buf.size(),
        );
        // **No re-reduction.** The kernel writes in the units it was handed, so
        // the range it was given is still the range — and re-deriving one here
        // is precisely what let a change to a single altitude region rescale
        // the entire map. It also cost two dispatches, one of them 64
        // workgroups over the whole heightmap, on every rebuild.
        queue.submit(Some(encoder.finish()));
    }

    /// Upload the rasterized painting.
    ///
    /// One write to one buffer, and only when something was painted: an
    /// unpainted document moves no mask bytes at all. This used to be two
    /// writes to two places, because the band masks had to reach a kernel with
    /// no spare binding and rode in the tail of its parameter block. The bands
    /// are gone and so is that arrangement — the erosion filter no longer reads
    /// paint, and its parameter buffer is a plain fixed-size header again.
    pub fn upload_paint(&mut self, queue: &wgpu::Queue, masks: &Masks) {
        if masks.has(0) || masks.has(1) {
            queue.write_buffer(
                &self.paint_mask_buf,
                0,
                bytemuck::cast_slice(masks.slice(0, CHANNELS)),
            );
        }
    }

    /// Raise and carve where the ground channel was painted, then re-reduce.
    ///
    /// Runs before the bedding operator and the erosion filter, so benches
    /// follow the shape that was sculpted and gullies cut down into it rather
    /// than being laid across it — the same ordering argument the bedding
    /// operator itself makes against the filter.
    pub fn paint_ground(&self, device: &wgpu::Device, queue: &wgpu::Queue) {
        self.write_paint_params(queue, GROUND_DEPTH);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ground paint"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ground paint pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.ground_pipeline);
            pass.set_bind_group(0, &self.ground_bg, &[]);
            let groups = self.size.div_ceil(8);
            pass.dispatch_workgroups(groups, groups, 1);
        }
        self.encode_reduce(&mut encoder);
        queue.submit(Some(encoder.finish()));
    }

    /// Soften where the smooth channel was painted. Writes into the ping-pong
    /// partner and copies back, then re-reduces — the average can pull the
    /// extremes in.
    /// Runs [`SMOOTH_PASSES`] times — see the note there. The kernel reads a
    /// neighbourhood so it cannot write in place; each pass is a dispatch plus
    /// the copy home, which is why the count is small and fixed rather than
    /// driven by a slider.
    pub fn paint_smooth(&self, device: &wgpu::Device, queue: &wgpu::Queue) {
        for _ in 0..SMOOTH_PASSES {
            self.paint_smooth_once(device, queue);
        }
    }

    fn paint_smooth_once(&self, device: &wgpu::Device, queue: &wgpu::Queue) {
        self.write_paint_params(queue, SMOOTH_RATE);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("smooth paint"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("smooth paint pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.smooth_pipeline);
            pass.set_bind_group(0, &self.smooth_bg, &[]);
            let groups = self.size.div_ceil(8);
            pass.dispatch_workgroups(groups, groups, 1);
        }
        encoder.copy_buffer_to_buffer(
            &self.heights_b,
            0,
            &self.heights_buf,
            0,
            self.heights_buf.size(),
        );
        self.encode_reduce(&mut encoder);
        queue.submit(Some(encoder.finish()));
    }

    fn write_paint_params(&self, queue: &wgpu::Queue, amount: f32) {
        #[repr(C)]
        #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
        struct Pp {
            size: u32,
            _a: u32,
            _b: u32,
            _c: u32,
            amount: f32,
            _d: f32,
            _e: f32,
            _f: f32,
        }
        queue.write_buffer(
            &self.pp_buf,
            0,
            bytemuck::bytes_of(&Pp {
                size: self.size,
                _a: 0,
                _b: 0,
                _c: 0,
                amount,
                _d: 0.0,
                _e: 0.0,
                _f: 0.0,
            }),
        );
    }

    /// Min/max reduction dispatches appended to an existing encoder.
    // Diagnostic-only (branch diag/webgpu-flicker-trace): reduce2 reads what
    // reduce1 wrote, and this is a shared helper called from erode()/beach()/
    // paint_smooth()/import — same missing-barrier risk as generate()'s chain
    // (see the comment there). Split into two passes for the same reason.
    fn encode_reduce(&self, encoder: &mut wgpu::CommandEncoder) {
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("reduce1 pass"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_pipeline(&self.reduce1);
            pass.dispatch_workgroups(NUM_GROUPS as u32, 1, 1);
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("reduce2 pass"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_pipeline(&self.reduce2);
            pass.dispatch_workgroups(1, 1, 1);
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
        self.heights_b = Self::scratch_buffer(device, size);
        let (ab, ba) = Self::make_erode_groups(
            device,
            &self.erode_bgl,
            &self.ep_buf,
            &heights,
            &self.heights_b,
        );
        self.erode_ab = ab;
        self.erode_ba = ba;
        let (ground, smooth) = Self::make_paint_groups(
            device,
            &self.ground_bgl,
            &self.smooth_bgl,
            &self.pp_buf,
            &self.paint_mask_buf,
            &heights,
            &minmax,
            &self.heights_b,
        );
        self.ground_bg = ground;
        self.smooth_bg = smooth;
        self.beach_bg =
            Self::make_beach_group(device, &self.beach_bgl, &heights, &minmax, &self.ep_buf);
        self.ridge_buf = Self::ridge_buffer(device, size);
        self.filter_bg = Self::make_filter_group(
            device,
            &self.filter_bgl,
            &self.fp_buf,
            &heights,
            &self.heights_b,
            &self.ridge_buf,
        );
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
        let lf = params.landform.sanitized();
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
                // The cut count, not the stored one — see
                // `burysu_core::terrain::effective_octaves`. The CPU reference
                // cuts identically, so the parity suite compares like with like.
                octaves: params
                    .octaves
                    .min(burysu_core::terrain::effective_octaves(self.size, params)),
                size: self.size,
                kind,
                frequency: params.frequency,
                lacunarity: params.lacunarity,
                gain: params.gain,
                shape: lf.shape.index(),
                land_amount: lf.amount,
                land_radius: lf.radius,
                land_warp: lf.warp,
                _pad: 0.0,
            }),
        );
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("noise"),
        });
        let groups = self.size.div_ceil(8);
        // Diagnostic-only (branch diag/webgpu-flicker-trace): these three
        // dispatches were chained in a single compute pass via pipeline
        // swaps, each depending on the previous one's writes to a shared
        // storage buffer (heights -> reduce1 -> reduce2/minmax). WebGPU
        // guarantees that ordering, but GLES has no native pass-barrier
        // semantics — Dawn's compatibility-mode backend has to synthesize
        // glMemoryBarrier calls itself, and a hands-off run on this Mali
        // board produced a non-deterministic terrain collapse (flat plane,
        // broken shadow, then the whole mesh vanishing) consistent with a
        // missed barrier surfacing as a read-before-write hazard. Splitting
        // into separate passes is a stronger, more explicit sync boundary
        // that's far less likely to hit that class of bug — testing whether
        // it stops the corruption.
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("noise pass"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_pipeline(&self.noise_pipeline);
            pass.dispatch_workgroups(groups, groups, 1);
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("reduce1 pass"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_pipeline(&self.reduce1);
            pass.dispatch_workgroups(NUM_GROUPS as u32, 1, 1);
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("reduce2 pass"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, &self.bind_group, &[]);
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
                shape: 0,
                land_amount: 0.0,
                land_radius: 1.0,
                land_warp: 0.0,
                _pad: 0.0,
            }),
        );
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("upload"),
        });
        // Diagnostic-only (branch diag/webgpu-flicker-trace): this used to
        // duplicate encode_reduce()'s old single-pass reduce1->reduce2 chain
        // inline instead of calling it -- the exact missing-barrier hazard
        // fixed there, but missed here since it read as a one-off "just
        // re-run the reduction" helper. DiamondSquare (Moonscape preset) and
        // PNG import are the only callers, which is why this only surfaced
        // after clicking a preset and never on the default terrain. Now
        // shares the fixed implementation instead of a second broken copy.
        self.encode_reduce(&mut encoder);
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

    /// Read the ridge map back to the CPU (parity tests).
    pub fn read_ridge(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> impl std::future::Future<Output = Result<Vec<f32>, String>> + 'static {
        Self::read_buffer(device, queue, &self.ridge_buf)
    }

    /// Read the raw heights back to the CPU (PNG export, tests).
    /// Returns an owned (`'static`) future so web callers can release any
    /// `RefCell` borrow before awaiting (the rAF loop re-borrows per frame).
    pub fn read_back(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> impl std::future::Future<Output = Result<Vec<f32>, String>> + 'static {
        Self::read_buffer(device, queue, &self.heights_buf)
    }

    fn read_buffer(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        src: &wgpu::Buffer,
    ) -> impl std::future::Future<Output = Result<Vec<f32>, String>> + 'static {
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: src.size(),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("readback"),
        });
        encoder.copy_buffer_to_buffer(src, 0, &staging, 0, staging.size());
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
