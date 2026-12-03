use std::sync::mpsc;

use anyhow::{Context, Result};
use bytemuck::{Pod, Zeroable};

use crate::params::CrtParams;

const SHADER_SOURCE: &str = include_str!("shaders.wgsl");

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BlurUniforms {
    blur: [f32; 2],
    _pad: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MixUniforms {
    modulate: f32,
    factor: f32,
    _pad: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CrtUniforms {
    resolution: [f32; 2],
    time: f32,
    curvature: f32,
    bgcolor: [f32; 3],
    aberration: f32,
    ghosting: f32,
    scanlines: f32,
    shadow_mask: f32,
    vignette: f32,
    noise: f32,
    flicker: f32,
    scale_ratio: f32,
    _pad: f32,
}

pub struct CrtRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    width: u32,
    height: u32,
    fps: f64,
    params: CrtParams,
    adapter_name: String,

    unpadded_bytes_per_row: u32,
    padded_bytes_per_row: u32,

    backbuffer: wgpu::Texture,
    output_tex: wgpu::Texture,
    output_view: wgpu::TextureView,

    // Double-buffered staging buffers for overlapped GPU shade + CPU pipe write.
    staging: [wgpu::Buffer; 2],

    blur_pipeline: wgpu::RenderPipeline,
    mix_pipeline: wgpu::RenderPipeline,
    crt_pipeline: wgpu::RenderPipeline,

    crt_uniform_buf: wgpu::Buffer,

    // Pre-built bind groups for both ping-pong phases (phase 0: prev=accum_a, next=accum_b; phase 1: swapped).
    phases: [PhaseBindGroups; 2],
    accum_views: [wgpu::TextureView; 2],
    blur_buf_view: wgpu::TextureView,
    blur_tmp_view: wgpu::TextureView,
    phase: usize,
}

struct PhaseBindGroups {
    // 1. blur(prev -> blur_buf, r=1.0)
    blur_prev_h: wgpu::BindGroup,
    blur_prev_v: wgpu::BindGroup,
    // 2. accumulate(backbuffer, blur_buf -> next)
    accumulate: wgpu::BindGroup,
    // 3. blend(backbuffer, next -> work[=prev])
    blend: wgpu::BindGroup,
    // 4. blur(work -> work, r=0.17)
    blur_work_small_h: wgpu::BindGroup,
    blur_work_small_v: wgpu::BindGroup,
    // 5. blur(work -> blur_buf, r=1.0)
    blur_work_wide_h: wgpu::BindGroup,
    blur_work_wide_v: wgpu::BindGroup,
    // 6. crt(work, blur_buf -> output_tex)
    crt: wgpu::BindGroup,
}

impl CrtRenderer {
    pub fn new(
        width: u32,
        height: u32,
        fps: f64,
        params: CrtParams,
        force_fallback_adapter: bool,
    ) -> Result<Self> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::all(),
            ..Default::default()
        });

        let adapter = pollster::block_on(async {
            if let Some(a) = instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    compatible_surface: None,
                    force_fallback_adapter,
                })
                .await
                .ok()
            {
                return Some(a);
            }
            if !force_fallback_adapter {
                return instance
                    .request_adapter(&wgpu::RequestAdapterOptions {
                        power_preference: wgpu::PowerPreference::LowPower,
                        compatible_surface: None,
                        force_fallback_adapter: true,
                    })
                    .await
                    .ok();
            }
            None
        })
        .context("No suitable wgpu adapter found (neither hardware GPU nor software fallback)")?;

        let info = adapter.get_info();
        let adapter_name = format!("{} ({:?})", info.name, info.backend);

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("crt-video device"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::downlevel_defaults()
                .using_resolution(adapter.limits()),
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
        }))
        .context("Failed to create wgpu logical device")?;

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("crt shaders"),
            source: wgpu::ShaderSource::Wgsl(SHADER_SOURCE.into()),
        });

        let nearest_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("nearest"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("linear"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        // Pipelines
        let blur_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("blur bgl"),
            entries: &[
                tex_entry(0),
                sampler_entry(1),
                uniform_entry(2),
            ],
        });
        let mix_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mix bgl"),
            entries: &[
                tex_entry(0),
                sampler_entry(1),
                tex_entry(2),
                sampler_entry(3),
                uniform_entry(4),
            ],
        });
        let crt_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("crt bgl"),
            entries: &[
                tex_entry(0),
                tex_entry(1),
                sampler_entry(2),
                uniform_entry(3),
            ],
        });

        let blur_pipeline = create_pass_pipeline(&device, &shader, &blur_bgl, "fs_blur");
        let mix_pipeline = create_pass_pipeline(&device, &shader, &mix_bgl, "fs_max_mix");
        let crt_pipeline = create_pass_pipeline(&device, &shader, &crt_bgl, "fs_crt");

        // Textures (all Rgba8Unorm to match legacy WebGL1 8-bit linear storage)
        let backbuffer = create_texture(
            &device,
            "backbuffer",
            width,
            height,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        let backbuffer_view = backbuffer.create_view(&Default::default());

        let fbo_usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT;
        let accum_a = create_texture(&device, "accum_a", width, height, fbo_usage);
        let accum_b = create_texture(&device, "accum_b", width, height, fbo_usage);
        let blur_buf = create_texture(&device, "blur_buf", width, height, fbo_usage);
        let blur_tmp = create_texture(&device, "blur_tmp", width, height, fbo_usage);

        let accum_a_view = accum_a.create_view(&Default::default());
        let accum_b_view = accum_b.create_view(&Default::default());
        let blur_buf_view = blur_buf.create_view(&Default::default());
        let blur_tmp_view = blur_tmp.create_view(&Default::default());

        let output_tex = create_texture(
            &device,
            "output",
            width,
            height,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let output_view = output_tex.create_view(&Default::default());

        // Clear persistent FBOs to opaque black once (matches legacy init).
        {
            let mut enc = device.create_command_encoder(&Default::default());
            for view in [&accum_a_view, &accum_b_view, &blur_buf_view, &blur_tmp_view] {
                let _pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("clear fbo"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: 0.0,
                                g: 0.0,
                                b: 0.0,
                                a: 1.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
            }
            queue.submit(Some(enc.finish()));
        }

        // Static uniform buffers
        let scale_ratio = if params.reference_height > 0.0 {
            params.reference_height / height as f32
        } else {
            1.0
        };
        let blur_scale = 1.0 / scale_ratio;

        let blur_wide_h_u = create_uniform_buf(
            &device,
            "blur wide h",
            &BlurUniforms {
                blur: [1.0 * blur_scale / width as f32, 0.0],
                _pad: [0.0; 2],
            },
        );
        let blur_wide_v_u = create_uniform_buf(
            &device,
            "blur wide v",
            &BlurUniforms {
                blur: [0.0, 1.0 * blur_scale / height as f32],
                _pad: [0.0; 2],
            },
        );
        let blur_small_h_u = create_uniform_buf(
            &device,
            "blur small h",
            &BlurUniforms {
                blur: [0.17 * blur_scale / width as f32, 0.0],
                _pad: [0.0; 2],
            },
        );
        let blur_small_v_u = create_uniform_buf(
            &device,
            "blur small v",
            &BlurUniforms {
                blur: [0.0, 0.17 * blur_scale / height as f32],
                _pad: [0.0; 2],
            },
        );
        let accum_u = create_uniform_buf(
            &device,
            "accum u",
            &MixUniforms {
                modulate: 1.0,
                factor: params.phosphor_decay,
                _pad: [0.0; 2],
            },
        );
        let blend_u = create_uniform_buf(
            &device,
            "blend u",
            &MixUniforms {
                modulate: 1.0,
                factor: params.phosphor_blend,
                _pad: [0.0; 2],
            },
        );
        let crt_uniform_buf = create_uniform_buf(
            &device,
            "crt u",
            &CrtUniforms {
                resolution: [width as f32, height as f32],
                time: 0.0,
                curvature: params.curvature,
                bgcolor: params.bg_color,
                aberration: params.aberration,
                ghosting: params.ghosting,
                scanlines: params.scanlines,
                shadow_mask: params.shadow_mask,
                vignette: params.vignette,
                noise: params.noise,
                flicker: params.flicker,
                scale_ratio,
                _pad: 0.0,
            },
        );

        let build_phase = |prev_view: &wgpu::TextureView, next_view: &wgpu::TextureView| {
            // In this phase: `prev_view` is read in step 1, then reused as `work` in steps 3..6,
            // while `next_view` holds the new accumulation untouched for the next frame.
            let work_view = prev_view;
            PhaseBindGroups {
                blur_prev_h: make_blur_bg(&device, &blur_bgl, prev_view, &linear_sampler, &blur_wide_h_u),
                blur_prev_v: make_blur_bg(&device, &blur_bgl, &blur_tmp_view, &linear_sampler, &blur_wide_v_u),
                accumulate: make_mix_bg(
                    &device,
                    &mix_bgl,
                    &backbuffer_view,
                    &nearest_sampler,
                    &blur_buf_view,
                    &linear_sampler,
                    &accum_u,
                ),
                blend: make_mix_bg(
                    &device,
                    &mix_bgl,
                    &backbuffer_view,
                    &nearest_sampler,
                    next_view,
                    &linear_sampler,
                    &blend_u,
                ),
                blur_work_small_h: make_blur_bg(&device, &blur_bgl, work_view, &linear_sampler, &blur_small_h_u),
                blur_work_small_v: make_blur_bg(&device, &blur_bgl, &blur_tmp_view, &linear_sampler, &blur_small_v_u),
                blur_work_wide_h: make_blur_bg(&device, &blur_bgl, work_view, &linear_sampler, &blur_wide_h_u),
                blur_work_wide_v: make_blur_bg(&device, &blur_bgl, &blur_tmp_view, &linear_sampler, &blur_wide_v_u),
                crt: device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("crt bg"),
                    layout: &crt_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(work_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&blur_buf_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(&linear_sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: crt_uniform_buf.as_entire_binding(),
                        },
                    ],
                }),
            }
        };

        let phase0 = build_phase(&accum_a_view, &accum_b_view);
        let phase1 = build_phase(&accum_b_view, &accum_a_view);

        let unpadded_bytes_per_row = width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bytes_per_row = unpadded_bytes_per_row.div_ceil(align) * align;
        let staging_size = padded_bytes_per_row as u64 * height as u64;

        let make_staging = |label| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: staging_size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            })
        };
        let staging = [make_staging("staging 0"), make_staging("staging 1")];

        Ok(Self {
            device,
            queue,
            width,
            height,
            fps,
            params,
            adapter_name,
            unpadded_bytes_per_row,
            padded_bytes_per_row,
            backbuffer,
            output_tex,
            output_view,
            staging,
            blur_pipeline,
            mix_pipeline,
            crt_pipeline,
            crt_uniform_buf,
            phases: [phase0, phase1],
            accum_views: [accum_a_view, accum_b_view],
            blur_buf_view,
            blur_tmp_view,
            phase: 0,
        })
    }

    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    /// Submit GPU work for one input RGBA frame into `staging[slot]`.
    pub fn submit_frame(&mut self, rgba: &[u8], frame_index: u64, slot: usize) {
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.backbuffer,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(self.unpadded_bytes_per_row),
                rows_per_image: Some(self.height),
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );

        let scale_ratio = if self.params.reference_height > 0.0 {
            self.params.reference_height / self.height as f32
        } else {
            1.0
        };
        let time = 1.5 * (frame_index as f64 / self.fps) as f32;
        let crt_u = CrtUniforms {
            resolution: [self.width as f32, self.height as f32],
            time,
            curvature: self.params.curvature,
            bgcolor: self.params.bg_color,
            aberration: self.params.aberration,
            ghosting: self.params.ghosting,
            scanlines: self.params.scanlines,
            shadow_mask: self.params.shadow_mask,
            vignette: self.params.vignette,
            noise: self.params.noise,
            flicker: self.params.flicker,
            scale_ratio,
            _pad: 0.0,
        };
        self.queue
            .write_buffer(&self.crt_uniform_buf, 0, bytemuck::bytes_of(&crt_u));

        let p = &self.phases[self.phase];
        let work_view = &self.accum_views[self.phase];
        let next_view = &self.accum_views[1 - self.phase];

        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("crt frame"),
            });

        // 1. Blur previous accumulation (r = 1.0) -> blur_buf
        draw_pass(&mut enc, &self.blur_tmp_view, &self.blur_pipeline, &p.blur_prev_h);
        draw_pass(&mut enc, &self.blur_buf_view, &self.blur_pipeline, &p.blur_prev_v);

        // 2. Accumulate backbuffer + blurred previous -> next_view (saved for next frame)
        draw_pass(&mut enc, next_view, &self.mix_pipeline, &p.accumulate);

        // 3. Blend backbuffer + next_view -> work_view (reusing now-free prev slot; no copy pass needed)
        draw_pass(&mut enc, work_view, &self.mix_pipeline, &p.blend);

        // 4. Slight beam softness blur on work_view (r = 0.17)
        draw_pass(&mut enc, &self.blur_tmp_view, &self.blur_pipeline, &p.blur_work_small_h);
        draw_pass(&mut enc, work_view, &self.blur_pipeline, &p.blur_work_small_v);

        // 5. Full halation blur on work_view (r = 1.0) -> blur_buf
        draw_pass(&mut enc, &self.blur_tmp_view, &self.blur_pipeline, &p.blur_work_wide_h);
        draw_pass(&mut enc, &self.blur_buf_view, &self.blur_pipeline, &p.blur_work_wide_v);

        // 6. Final CRT pass -> output_tex (already top-down)
        draw_pass(&mut enc, &self.output_view, &self.crt_pipeline, &p.crt);

        // 7. Copy output_tex -> staging[slot]
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.output_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &self.staging[slot],
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.padded_bytes_per_row),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );

        self.queue.submit(Some(enc.finish()));
        self.phase = 1 - self.phase;
    }

    /// Map `staging[slot]` and stream its tight RGBA rows to `writer`.
    pub fn readback_slot(&self, slot: usize, writer: &mut impl std::io::Write) -> Result<()> {
        let buf = &self.staging[slot];
        let slice = buf.slice(..);
        let (tx, rx) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = self.device.poll(wgpu::PollType::wait());
        rx.recv()
            .context("GPU readback channel closed")?
            .context("Failed to map GPU staging buffer")?;

        {
            let data = slice.get_mapped_range();
            if self.padded_bytes_per_row == self.unpadded_bytes_per_row {
                writer.write_all(&data)?;
            } else {
                let padded = self.padded_bytes_per_row as usize;
                let unpadded = self.unpadded_bytes_per_row as usize;
                for row in 0..self.height as usize {
                    let start = row * padded;
                    writer.write_all(&data[start..start + unpadded])?;
                }
            }
        }
        buf.unmap();
        Ok(())
    }
}

fn draw_pass(
    enc: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    bind_group: &wgpu::BindGroup,
) {
    let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: None,
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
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
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind_group, &[]);
    pass.draw(0..3, 0..1);
}

fn create_pass_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    bgl: &wgpu::BindGroupLayout,
    fs_entry: &str,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(fs_entry),
        bind_group_layouts: &[bgl],
        push_constant_ranges: &[],
    });

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(fs_entry),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_fullscreen"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fs_entry),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    })
}

fn create_texture(
    device: &wgpu::Device,
    label: &str,
    width: u32,
    height: u32,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage,
        view_formats: &[],
    })
}

fn create_uniform_buf<T: Pod>(device: &wgpu::Device, label: &str, data: &T) -> wgpu::Buffer {
    let bytes = bytemuck::bytes_of(data);
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: bytes.len() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: true,
    });
    buf.slice(..).get_mapped_range_mut().copy_from_slice(bytes);
    buf.unmap();
    buf
}

fn tex_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

fn uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn make_blur_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    tex: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    uniform: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("blur bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(tex),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: uniform.as_entire_binding(),
            },
        ],
    })
}

fn make_mix_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    tex0: &wgpu::TextureView,
    samp0: &wgpu::Sampler,
    tex1: &wgpu::TextureView,
    samp1: &wgpu::Sampler,
    uniform: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("mix bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(tex0),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(samp0),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(tex1),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(samp1),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: uniform.as_entire_binding(),
            },
        ],
    })
}
