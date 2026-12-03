use std::sync::mpsc;

use anyhow::{Context, Result, bail};
use bytemuck::{Pod, Zeroable};

use crate::params::CrtParams;

const SHADER_SOURCE: &str = include_str!("shaders.wgsl");

/// Exact coefficient converting separable 9-tap Gaussian radius `r <= 0.25` to 4-tap 2D bilinear offset:
/// `p = r * (w1 + 2*w2 + 3*w3 + 4*w4)`, offset = `2 * p`.
pub const SOFT2D_OFFSET_FACTOR: f32 = (2.0_f64
    * (0.1945945946 + 2.0 * 0.1216216216 + 3.0 * 0.0540540541 + 4.0 * 0.0162162162))
    as f32;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BlurUniforms {
    step: [f32; 2],
    _pad: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct AccumUniforms {
    blur_v: [f32; 2],
    decay: f32,
    blend: f32,
    color_flags: u32,
    _pad: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct CrtUniforms {
    resolution: [f32; 2],
    time: f32,
    curvature: f32,
    bgcolor: [f32; 3],
    aberration: f32,
    tint: [f32; 3],
    ghosting: f32,
    scanlines: f32,
    scanline_density: f32,
    scanline_speed: f32,
    shadow_mask: f32,
    vignette: f32,
    noise: f32,
    flicker: f32,
    brightness: f32,
    black_lift: f32,
    scale_ratio: f32,
    _pad: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PackUniforms {
    width: u32,
    height: u32,
    y_size: u32,
    uv_size: u32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct InputColorSpec {
    pub bt709: bool,
    pub full_range: bool,
}

struct RenderStep {
    pipeline: usize,
    targets: [Option<wgpu::TextureView>; 2],
    bg: wgpu::BindGroup,
}

pub struct CrtRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    width: u32,
    height: u32,
    fps: f64,
    params: CrtParams,
    scale_ratio: f32,
    adapter_name: String,
    use_phosphor: bool,
    yuv_bytes: usize,
    pack_words: u32,
    y_tex: wgpu::Texture,
    u_tex: wgpu::Texture,
    v_tex: wgpu::Texture,
    pack_buf: wgpu::Buffer,
    staging: [wgpu::Buffer; 2],
    pipelines: [wgpu::RenderPipeline; 4], // 0: blur, 1: soft2d, 2: accum_blend, 3: crt
    pack_pipeline: wgpu::ComputePipeline,
    pack_bg: wgpu::BindGroup,
    crt_uniform_buf: wgpu::Buffer,
    phases: [Vec<RenderStep>; 2],
    phase: usize,
}

impl CrtRenderer {
    pub fn new(
        width: u32,
        height: u32,
        fps: f64,
        params: CrtParams,
        color: InputColorSpec,
        force_fallback_adapter: bool,
    ) -> Result<Self> {
        params.validate()?;
        if width < 2 || height < 2 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
            bail!("Dimensions must be even and >= 2 (got {width}x{height})");
        }
        if !fps.is_finite() || fps <= 0.0 {
            bail!("FPS must be finite and > 0 (got {fps})");
        }

        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::PRIMARY | wgpu::Backends::SECONDARY,
            ..Default::default()
        });
        let adapter = pollster::block_on(async {
            let primary = instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    compatible_surface: None,
                    force_fallback_adapter,
                })
                .await
                .ok();
            if primary.is_some() || force_fallback_adapter {
                return primary;
            }
            instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    compatible_surface: None,
                    force_fallback_adapter: true,
                })
                .await
                .ok()
        })
        .context("No suitable wgpu adapter found (neither hardware GPU nor software fallback)")?;

        let max_dim = adapter.limits().max_texture_dimension_2d;
        if width > max_dim || height > max_dim {
            bail!("Dimensions {width}x{height} exceed GPU max texture size {max_dim}");
        }

        let info = adapter.get_info();
        let adapter_name = format!("{} ({:?})", info.name, info.backend);
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("crt-video"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
        }))
        .context("Failed to create wgpu logical device")?;

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("crt shaders"),
            source: wgpu::ShaderSource::Wgsl(SHADER_SOURCE.into()),
        });
        let nearest = make_sampler(&device, wgpu::FilterMode::Nearest);
        let linear = make_sampler(&device, wgpu::FilterMode::Linear);
        let pipelines = [
            make_render_pipeline(&device, &shader, "fs_blur", 1),
            make_render_pipeline(&device, &shader, "fs_soft2d", 1),
            make_render_pipeline(&device, &shader, "fs_accum_blend", 2),
            make_render_pipeline(&device, &shader, "fs_crt", 1),
        ];
        let pack_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("cs_pack_yuv420"),
            layout: None,
            module: &shader,
            entry_point: Some("cs_pack_yuv420"),
            compilation_options: Default::default(),
            cache: None,
        });

        let in_use = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
        let fbo_use = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT;
        let r8 = wgpu::TextureFormat::R8Unorm;
        let rgba8 = wgpu::TextureFormat::Rgba8Unorm;
        let y_tex = make_tex(&device, width, height, r8, in_use);
        let u_tex = make_tex(&device, width / 2, height / 2, r8, in_use);
        let v_tex = make_tex(&device, width / 2, height / 2, r8, in_use);
        let fbos: Vec<_> = (0..6)
            .map(|_| make_tex(&device, width, height, rgba8, fbo_use))
            .collect();
        let views: Vec<_> = fbos
            .iter()
            .map(|t| t.create_view(&Default::default()))
            .collect();
        let (acc0, acc1, work, blur_buf, blur_tmp, output) = (
            &views[0], &views[1], &views[2], &views[3], &views[4], &views[5],
        );
        let [yv, uv, vv] = [&y_tex, &u_tex, &v_tex].map(|t| t.create_view(&Default::default()));

        let mut enc = device.create_command_encoder(&Default::default());
        for view in [acc0, acc1, blur_buf, blur_tmp] {
            let _ = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(clear_att(view))],
                ..Default::default()
            });
        }
        queue.submit(Some(enc.finish()));

        let scale_ratio = if params.reference_height > 0.0 {
            params.reference_height / height as f32
        } else {
            1.0
        };
        let blur_scale = 1.0 / scale_ratio;
        let use_phosphor = params.phosphor_decay > 0.0 || params.phosphor_blend > 0.0;
        let use_prev_blur = use_phosphor && params.blur_radius > 0.0;
        let eff_soft = params.softness_radius * blur_scale;
        let use_halation = params.ghosting > 0.0 && params.blur_radius > 0.0;

        let blur_u = |x: f32, y: f32| {
            make_ubuf(
                &device,
                &BlurUniforms {
                    step: [x, y],
                    _pad: [0.0; 2],
                },
            )
        };
        let (wf, hf) = (width as f32, height as f32);
        let wide_h = blur_u(params.blur_radius * blur_scale / wf, 0.0);
        let wide_v = blur_u(0.0, params.blur_radius * blur_scale / hf);
        let soft2d_u = blur_u(
            eff_soft * SOFT2D_OFFSET_FACTOR / wf,
            eff_soft * SOFT2D_OFFSET_FACTOR / hf,
        );
        let soft_h = blur_u(eff_soft / wf, 0.0);
        let soft_v = blur_u(0.0, eff_soft / hf);
        let accum_u = make_ubuf(
            &device,
            &AccumUniforms {
                blur_v: [0.0, params.blur_radius * blur_scale / hf],
                decay: params.phosphor_decay,
                blend: params.phosphor_blend,
                color_flags: (color.bt709 as u32)
                    | ((color.full_range as u32) << 1)
                    | ((use_prev_blur as u32) << 2),
                _pad: [0; 3],
            },
        );
        let crt_uniform_buf = make_ubuf(
            &device,
            &crt_uniforms(width, height, 0.0, &params, scale_ratio),
        );

        let y_size = width * height;
        let uv_size = (width / 2) * (height / 2);
        let yuv_bytes = (y_size + 2 * uv_size) as usize;
        let pack_words = yuv_bytes.div_ceil(4) as u32;
        let pack_bytes = pack_words as u64 * 4;
        let pack_u = make_ubuf(
            &device,
            &PackUniforms {
                width,
                height,
                y_size,
                uv_size,
            },
        );
        let pack_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pack_buf"),
            size: pack_bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let staging = [0, 1].map(|_| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("staging"),
                size: pack_bytes,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            })
        });

        use wgpu::BindingResource as Res;
        let bgls = [0, 1, 2, 3].map(|i| pipelines[i].get_bind_group_layout(0));
        let blur_step = |pipe: usize,
                         src: &wgpu::TextureView,
                         dst: &wgpu::TextureView,
                         u: &wgpu::Buffer| RenderStep {
            pipeline: pipe,
            targets: [Some(dst.clone()), None],
            bg: make_bg(
                &device,
                &bgls[pipe],
                &[
                    Res::TextureView(src),
                    Res::Sampler(&linear),
                    u.as_entire_binding(),
                ],
            ),
        };

        let phases = [0usize, 1].map(|p| {
            let (prev_acc, next_acc) = if p == 0 { (acc0, acc1) } else { (acc1, acc0) };
            let mut steps = Vec::with_capacity(7);
            if use_prev_blur {
                steps.push(blur_step(0, prev_acc, blur_tmp, &wide_h));
            }
            let prev_src = if use_prev_blur { blur_tmp } else { prev_acc };
            steps.push(RenderStep {
                pipeline: 2,
                targets: [Some(next_acc.clone()), Some(work.clone())],
                bg: make_bg(
                    &device,
                    &bgls[2],
                    &[
                        Res::TextureView(&yv),
                        Res::TextureView(&uv),
                        Res::TextureView(&vv),
                        Res::TextureView(prev_src),
                        Res::Sampler(&nearest),
                        Res::Sampler(&linear),
                        accum_u.as_entire_binding(),
                    ],
                ),
            });
            let (main_v, wide_tmp) = if eff_soft <= 0.0 {
                (work, blur_tmp)
            } else if eff_soft <= 0.25 {
                steps.push(blur_step(1, work, blur_tmp, &soft2d_u));
                (blur_tmp, work)
            } else {
                steps.push(blur_step(0, work, blur_buf, &soft_h));
                steps.push(blur_step(0, blur_buf, blur_tmp, &soft_v));
                (blur_tmp, work)
            };
            let crt_blur = if use_halation {
                steps.push(blur_step(0, main_v, wide_tmp, &wide_h));
                steps.push(blur_step(0, wide_tmp, blur_buf, &wide_v));
                blur_buf
            } else {
                main_v
            };
            steps.push(RenderStep {
                pipeline: 3,
                targets: [Some(output.clone()), None],
                bg: make_bg(
                    &device,
                    &bgls[3],
                    &[
                        Res::TextureView(main_v),
                        Res::TextureView(crt_blur),
                        Res::Sampler(&linear),
                        crt_uniform_buf.as_entire_binding(),
                    ],
                ),
            });
            steps
        });

        let pack_bg = make_bg(
            &device,
            &pack_pipeline.get_bind_group_layout(0),
            &[
                Res::TextureView(output),
                Res::Sampler(&linear),
                pack_buf.as_entire_binding(),
                pack_u.as_entire_binding(),
            ],
        );

        Ok(Self {
            device,
            queue,
            width,
            height,
            fps,
            params,
            scale_ratio,
            adapter_name,
            use_phosphor,
            yuv_bytes,
            pack_words,
            y_tex,
            u_tex,
            v_tex,
            pack_buf,
            staging,
            pipelines,
            pack_pipeline,
            pack_bg,
            crt_uniform_buf,
            phases,
            phase: 0,
        })
    }

    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    pub fn yuv_frame_bytes(&self) -> usize {
        self.yuv_bytes
    }

    pub fn active_pass_count(&self) -> usize {
        self.phases[0].len()
    }

    /// Upload a tightly packed YUV420p frame and submit GPU work into `staging[slot]`.
    pub fn submit_yuv420(
        &mut self,
        yuv: &[u8],
        frame_index: u64,
        slot: usize,
    ) -> wgpu::SubmissionIndex {
        let y_len = (self.width * self.height) as usize;
        let uv_len = ((self.width / 2) * (self.height / 2)) as usize;
        for (tex, w, h, data) in [
            (&self.y_tex, self.width, self.height, &yuv[..y_len]),
            (
                &self.u_tex,
                self.width / 2,
                self.height / 2,
                &yuv[y_len..y_len + uv_len],
            ),
            (
                &self.v_tex,
                self.width / 2,
                self.height / 2,
                &yuv[y_len + uv_len..self.yuv_bytes],
            ),
        ] {
            write_plane(&self.queue, tex, w, h, data);
        }

        let time = self.params.time_scale * (frame_index as f64 / self.fps) as f32;
        let u = crt_uniforms(
            self.width,
            self.height,
            time,
            &self.params,
            self.scale_ratio,
        );
        self.queue
            .write_buffer(&self.crt_uniform_buf, 0, bytemuck::bytes_of(&u));

        let mut enc = self.device.create_command_encoder(&Default::default());
        for step in &self.phases[self.phase] {
            let atts = [
                step.targets[0].as_ref().map(clear_att),
                step.targets[1].as_ref().map(clear_att),
            ];
            let n = if step.targets[1].is_some() { 2 } else { 1 };
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &atts[..n],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipelines[step.pipeline]);
            pass.set_bind_group(0, &step.bg, &[]);
            pass.draw(0..3, 0..1);
        }
        {
            let mut cpass = enc.begin_compute_pass(&Default::default());
            cpass.set_pipeline(&self.pack_pipeline);
            cpass.set_bind_group(0, &self.pack_bg, &[]);
            cpass.dispatch_workgroups(self.pack_words.div_ceil(256), 1, 1);
        }
        enc.copy_buffer_to_buffer(
            &self.pack_buf,
            0,
            &self.staging[slot],
            0,
            self.pack_words as u64 * 4,
        );

        let sub = self.queue.submit(Some(enc.finish()));
        if self.use_phosphor {
            self.phase = 1 - self.phase;
        }
        sub
    }

    /// Wait strictly for `sub` (letting the next frame overlap on the GPU) and copy packed YUV420p into `dst`.
    pub fn readback_slot_into(
        &self,
        slot: usize,
        sub: wgpu::SubmissionIndex,
        dst: &mut [u8],
    ) -> Result<()> {
        let buf = &self.staging[slot];
        let slice = buf.slice(..);
        let (tx, rx) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        self.device
            .poll(wgpu::PollType::wait_for(sub))
            .context("GPU poll failed during frame readback")?;
        rx.recv()
            .context("GPU readback channel closed")?
            .context("Failed to map GPU staging buffer")?;
        dst[..self.yuv_bytes].copy_from_slice(&slice.get_mapped_range()[..self.yuv_bytes]);
        buf.unmap();
        Ok(())
    }
}

fn crt_uniforms(
    width: u32,
    height: u32,
    time: f32,
    p: &CrtParams,
    scale_ratio: f32,
) -> CrtUniforms {
    CrtUniforms {
        resolution: [width as f32, height as f32],
        time,
        curvature: p.curvature,
        bgcolor: p.bg_color,
        aberration: p.aberration,
        tint: p.tint,
        ghosting: p.ghosting,
        scanlines: p.scanlines,
        scanline_density: p.scanline_density,
        scanline_speed: p.scanline_speed,
        shadow_mask: p.shadow_mask,
        vignette: p.vignette,
        noise: p.noise,
        flicker: p.flicker,
        brightness: p.brightness,
        black_lift: p.black_lift,
        scale_ratio,
        _pad: [0.0; 2],
    }
}

fn clear_att(view: &wgpu::TextureView) -> wgpu::RenderPassColorAttachment<'_> {
    wgpu::RenderPassColorAttachment {
        view,
        resolve_target: None,
        ops: wgpu::Operations {
            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
            store: wgpu::StoreOp::Store,
        },
    }
}

fn make_render_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    fs_entry: &str,
    target_count: usize,
) -> wgpu::RenderPipeline {
    let targets: Vec<_> = (0..target_count)
        .map(|_| {
            Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })
        })
        .collect();
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(fs_entry),
        layout: None,
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_fullscreen"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fs_entry),
            targets: &targets,
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    })
}

fn make_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    resources: &[wgpu::BindingResource<'_>],
) -> wgpu::BindGroup {
    let entries: Vec<_> = resources
        .iter()
        .enumerate()
        .map(|(i, r)| wgpu::BindGroupEntry {
            binding: i as u32,
            resource: r.clone(),
        })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout,
        entries: &entries,
    })
}

fn make_sampler(device: &wgpu::Device, filter: wgpu::FilterMode) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: filter,
        min_filter: filter,
        ..Default::default()
    })
}

fn make_tex(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

fn make_ubuf<T: Pod>(device: &wgpu::Device, data: &T) -> wgpu::Buffer {
    let bytes = bytemuck::bytes_of(data);
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes.len() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: true,
    });
    buf.slice(..).get_mapped_range_mut().copy_from_slice(bytes);
    buf.unmap();
    buf
}

fn write_plane(queue: &wgpu::Queue, texture: &wgpu::Texture, width: u32, height: u32, data: &[u8]) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
}
