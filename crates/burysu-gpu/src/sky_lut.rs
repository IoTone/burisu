//! The physical sky's lookup tables — see `atmosphere.wgsl` for the model.
//!
//! Three tables, each a render pass over a small texture, each rebuilt only
//! when something it depends on changes:
//!
//! | table | size | depends on | cost |
//! |---|---|---|---|
//! | transmittance | 256×64 | the atmosphere | once, or on a haze/ozone change |
//! | multiple scattering | 32×32 | the atmosphere | same |
//! | sky view | 192×108 | the atmosphere **and the sun** | when the sun moves |
//!
//! So dragging the sun dome costs one 192×108 pass with a 32-step march — a
//! fraction of a millisecond — and moving the camera costs nothing at all,
//! because the table is in view-independent coordinates.

/// Sizes. The transmittance table is wide because its interesting variation is
/// all in the view-zenith axis near the horizon; the multiple-scattering table
/// is tiny because it is smooth in both axes and gets added isotropically.
const TRANSMITTANCE: (u32, u32) = (256, 64);
const MULTISCATTER: (u32, u32) = (32, 32);
const SKYVIEW: (u32, u32) = (192, 108);

/// Everything the atmosphere passes read. Two texels, so the fragment stages
/// keep to the house rule of reading only textures.
#[derive(Clone, Copy, PartialEq)]
pub struct Atmosphere {
    pub sun_dir: [f32; 3],
    pub sun_irradiance: f32,
    /// Aerosol density multiplier. 1 is clear air; haze, dust and overcast
    /// raise it, and it is what turns the sky white around the sun.
    pub haze: f32,
    /// Ozone multiplier. 1 is Earth. Turning it off makes twilight grey, which
    /// is the fastest way to see what ozone is for.
    pub ozone: f32,
    pub ground_albedo: f32,
}

impl Default for Atmosphere {
    fn default() -> Self {
        Self {
            sun_dir: [0.5, 0.6, 0.62],
            sun_irradiance: 1.0,
            haze: 1.0,
            ozone: 1.0,
            ground_albedo: 0.1,
        }
    }
}

/// What a table depends on, so it is not rebuilt when nothing did.
#[derive(Clone, Copy, PartialEq)]
struct MediumKey {
    haze: u32,
    ozone: u32,
}

impl MediumKey {
    fn of(a: &Atmosphere) -> Self {
        // Quantised: a slider drag produces a continuous stream of values and
        // rebuilding two tables for a change of 1e-7 is work for nothing.
        Self {
            haze: (a.haze * 512.0) as u32,
            ozone: (a.ozone * 512.0) as u32,
        }
    }
}

pub struct SkyTables {
    params: wgpu::Texture,
    transmittance: wgpu::Texture,
    multiscatter: wgpu::Texture,
    skyview: wgpu::Texture,
    transmittance_pipeline: wgpu::RenderPipeline,
    multiscatter_pipeline: wgpu::RenderPipeline,
    skyview_pipeline: wgpu::RenderPipeline,
    transmittance_bg: wgpu::BindGroup,
    multiscatter_bg: wgpu::BindGroup,
    skyview_bg: wgpu::BindGroup,
    medium: Option<MediumKey>,
    sun: Option<[f32; 4]>,
}

fn lut_texture(device: &wgpu::Device, label: &str, size: (u32, u32)) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        // 16-bit float: renderable everywhere, and radiance spans a few orders
        // of magnitude between the zenith at noon and the sky at twilight, so
        // a normalised format would band badly.
        format: wgpu::TextureFormat::Rgba16Float,
        // COPY_SRC: diagnostic-only (branch diag/webgpu-flicker-trace), for
        // SkyTables::fence()'s copy_texture_to_buffer.
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn view(t: &wgpu::Texture) -> wgpu::TextureView {
    t.create_view(&wgpu::TextureViewDescriptor::default())
}

impl SkyTables {
    pub fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("atmosphere"),
            source: wgpu::ShaderSource::Wgsl(include_str!("atmosphere.wgsl").into()),
        });

        let params = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("atmosphere params"),
            size: wgpu::Extent3d {
                width: 2,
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
        let transmittance = lut_texture(device, "transmittance lut", TRANSMITTANCE);
        let multiscatter = lut_texture(device, "multiscatter lut", MULTISCATTER);
        let skyview = lut_texture(device, "skyview lut", SKYVIEW);

        // One layout per pass, holding only what that entry point reaches — a
        // pass cannot bind the table it is drawing into.
        let make_layout = |label: &str, n: u32| {
            let entries: Vec<_> = (0..n).map(texture_entry).collect();
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &entries,
            })
        };
        let l1 = make_layout("atmos params only", 1);
        let l2 = make_layout("atmos + transmittance", 2);
        let l3 = make_layout("atmos + both tables", 3);

        let make_pipeline = |label: &str,
                             layout: &wgpu::BindGroupLayout,
                             entry: &str,
                             format: wgpu::TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(
                    &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some(label),
                        bind_group_layouts: &[layout],
                        push_constant_ranges: &[],
                    }),
                ),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("lut_vs"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            })
        };
        let fmt = wgpu::TextureFormat::Rgba16Float;

        let bind = |label: &str, layout: &wgpu::BindGroupLayout, texs: &[&wgpu::Texture]| {
            let views: Vec<_> = texs.iter().map(|t| view(t)).collect();
            let entries: Vec<_> = views
                .iter()
                .enumerate()
                .map(|(i, v)| wgpu::BindGroupEntry {
                    binding: i as u32,
                    resource: wgpu::BindingResource::TextureView(v),
                })
                .collect();
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout,
                entries: &entries,
            })
        };

        Self {
            transmittance_pipeline: make_pipeline("transmittance", &l1, "transmittance_fs", fmt),
            multiscatter_pipeline: make_pipeline("multiscatter", &l2, "multiscatter_fs", fmt),
            skyview_pipeline: make_pipeline("skyview", &l3, "skyview_fs", fmt),
            transmittance_bg: bind("transmittance bg", &l1, &[&params]),
            multiscatter_bg: bind("multiscatter bg", &l2, &[&params, &transmittance]),
            skyview_bg: bind("skyview bg", &l3, &[&params, &transmittance, &multiscatter]),
            params,
            transmittance,
            multiscatter,
            skyview,
            medium: None,
            sun: None,
        }
    }

    /// The table the rest of the renderer reads.
    pub fn skyview(&self) -> &wgpu::Texture {
        &self.skyview
    }

    /// Rebuild whatever the change invalidated, and nothing else.
    pub fn update(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, a: &Atmosphere) {
        let medium = MediumKey::of(a);
        let sun = [a.sun_dir[0], a.sun_dir[1], a.sun_dir[2], a.sun_irradiance];
        let medium_stale = self.medium != Some(medium);
        if !medium_stale && self.sun == Some(sun) {
            return;
        }
        self.medium = Some(medium);
        self.sun = Some(sun);

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.params,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&[sun, [a.haze, a.ozone, a.ground_albedo, 1.0]]),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(32),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 2,
                height: 1,
                depth_or_array_layers: 1,
            },
        );

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("sky tables"),
        });
        let pass = |encoder: &mut wgpu::CommandEncoder,
                    label: &str,
                    target: &wgpu::Texture,
                    pipeline: &wgpu::RenderPipeline,
                    bg: &wgpu::BindGroup| {
            let v = view(target);
            let mut p = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &v,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            p.set_pipeline(pipeline);
            p.set_bind_group(0, bg, &[]);
            p.draw(0..3, 0..1);
        };

        // Diagnostic-only (branch diag/webgpu-flicker-trace): these three
        // passes were all in one submission. Each is its own render pass
        // (correct already), but skyview *samples* the multiscatter texture
        // that the previous pass just rendered into, and multiscatter
        // samples transmittance the same way -- a render-to-texture-then-
        // sample dependency across a pass boundary, same submission. That is
        // the next-most-likely spot for the missing-barrier class of bug
        // already found and fixed twice elsewhere (compute-pass pipeline
        // swaps, and unfenced cross-submission GPU work): write_environment
        // re-runs this on EVERY terrain/material edit, and a scene that gets
        // progressively darker the more you click, with zero WebGPU/GL
        // errors logged, matches a skyview pass occasionally sampling an
        // incompletely-visible multiscatter/transmittance write. Forcing a
        // real submission boundary between passes is a much stronger sync
        // guarantee than a pass boundary alone turned out to be.
        if medium_stale {
            pass(
                &mut encoder,
                "transmittance",
                &self.transmittance,
                &self.transmittance_pipeline,
                &self.transmittance_bg,
            );
            queue.submit(Some(encoder.finish()));
            encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("sky tables"),
            });
            pass(
                &mut encoder,
                "multiscatter",
                &self.multiscatter,
                &self.multiscatter_pipeline,
                &self.multiscatter_bg,
            );
            queue.submit(Some(encoder.finish()));
            encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("sky tables"),
            });
        }
        pass(
            &mut encoder,
            "skyview",
            &self.skyview,
            &self.skyview_pipeline,
            &self.skyview_bg,
        );
        queue.submit(Some(encoder.finish()));
    }

    /// Diagnostic-only (branch diag/webgpu-flicker-trace): resolves once the
    /// skyview LUT write above is actually visible, not just submitted --
    /// same portable browser-fence technique as `NoiseGen::fence` (a copy +
    /// `map_async`, since `Queue::on_submitted_work_done` isn't implemented
    /// in wgpu's browser backend). `Renderer::wait_idle` only fenced on
    /// `minmax_buf` (terrain heights), a completely different resource from
    /// transmittance/multiscatter/skyview -- so it never actually proved the
    /// sky-LUT chain had landed. Skyview is the last stage, so waiting on it
    /// implies the two passes it depends on already did too.
    pub fn fence(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> impl std::future::Future<Output = ()> + 'static {
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sky fence"),
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("sky fence"),
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.skyview,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(1),
                },
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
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
}
