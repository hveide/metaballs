//! wgpu renderer for the Metaballs wallpaper.
//!
//! One `Renderer` holds the pipelines for a device. Each output (a monitor, a
//! preview pane, a snapshot) has a `View` with its own uniforms and off-screen
//! targets. A frame is drawn in linear HDR (`Rgba16Float`) at a reduced internal
//! resolution and scaled up to the output in one pass with Catmull-Rom filtering,
//! gentle highlight rolloff, and native-resolution dithering.
//!
//! The shaders in `shaders/` are ports of the lab's GLSL; see the comments
//! there for how each renderer works.

use metaballs_core::scene::{MAX_BALLS, MAX_PARTICLES};
use metaballs_core::{EngineKind, Frame, Params};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

mod gpu;
pub use gpu::Gpu;

const FIELD_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const SCENE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Bytes per splat instance: x, y, z, radius, heat.
const INSTANCE_SIZE: u64 = 20;
/// Depth relief of the splat renderer: sharpness of the soft-max over particle
/// depth, and how much of it reaches the surface.
const SPLAT_KZ: f32 = 8.0;
const SPLAT_Z_AMOUNT: f32 = 0.4;
const SPLAT_BULGE: f32 = 2.2;

const TIMER_IDLE: u8 = 0;
const TIMER_PENDING: u8 = 1;
const TIMER_READY: u8 = 2;
const TIMER_FAILED: u8 = 3;

/// Mirrors `Globals` in shaders/common.wgsl.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Globals {
    res: [f32; 2],
    ext: [f32; 2],
    col_a: [f32; 4],
    col_b: [f32; 4],
    bg_top: [f32; 4],
    bg_bot: [f32; 4],
    rim_col: [f32; 4],
    light_col: [f32; 4],
    halo_col: [f32; 4],
    env_lo: [f32; 4],
    env_hi: [f32; 4],
    light: [f32; 4],
    mat_a: [f32; 4],
    mat_b: [f32; 4],
    mat_c: [f32; 4],
    mat_d: [f32; 4],
    back: [[f32; 4]; 3],
    back_a: [f32; 4],
    back_off: [f32; 2],
    cam_off: [f32; 2],
    color_mode: u32,
    back_n: u32,
    count: u32,
    steps: u32,
    e0: [f32; 4],
    e1: [f32; 4],
    e2: [f32; 4],
    post: [f32; 4],
    balls: [[f32; 4]; MAX_BALLS],
    /// x = heat, y = support radius R, z = 1/R^2, w = 1/R^3
    heat: [[f32; 4]; MAX_BALLS],
}

/// Mirrors `PresentParams` in shaders/blit.wgsl.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct PresentParams {
    res: [f32; 2],
    brightness: f32,
    upscale: f32,
}

fn v4(c: [f32; 3]) -> [f32; 4] {
    [c[0], c[1], c[2], 0.0]
}

/// Internal render size for an output of `width` x `height` physical pixels at
/// the given display scale. Same rule as the lab: logical size, times the pixel
/// ratio capped by the setting, times the render scale. `adapt` (0.5..1) is the
/// extra reduction chosen by the GPU budget.
pub fn internal_size(p: &Params, width: u32, height: u32, scale_factor: f32, adapt: f32) -> (u32, u32) {
    let dpr = scale_factor.max(0.5);
    let k = (dpr.min(p.max_dpr) / dpr) * p.res_scale * adapt;
    let w = ((width as f32 * k).round() as u32).clamp(32, width.max(32));
    let h = ((height as f32 * k).round() as u32).clamp(32, height.max(32));
    (w, h)
}

struct SceneTarget {
    w: u32,
    h: u32,
    view: wgpu::TextureView,
    bind: wgpu::BindGroup,
}

struct FieldTarget {
    w: u32,
    h: u32,
    /// One view per mip level, for rendering into it.
    levels: Vec<wgpu::TextureView>,
    /// `level_binds[i]` samples level i only (the source when building level i + 1).
    level_binds: Vec<wgpu::BindGroup>,
    /// Samples the whole chain.
    bind: wgpu::BindGroup,
}

/// Non-blocking hardware GPU timer using `TIMESTAMP_QUERY`. Never stalls the pipeline.
struct GpuTimer {
    queries: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readback: wgpu::Buffer,
    period_ns: f64,
    state: Arc<AtomicU8>,
}

/// Per-output GPU state.
pub struct View {
    globals: wgpu::Buffer,
    globals_bind: wgpu::BindGroup,
    present_buf: wgpu::Buffer,
    present_bind: wgpu::BindGroup,
    instances: wgpu::Buffer,
    instance_data: Vec<f32>,
    scene: Option<SceneTarget>,
    field: Option<FieldTarget>,
    timer: Option<GpuTimer>,
}

impl View {
    /// Internal resolution of the last frame drawn.
    pub fn internal_size(&self) -> (u32, u32) {
        self.scene.as_ref().map(|s| (s.w, s.h)).unwrap_or((0, 0))
    }

    /// True if this view can measure GPU time without blocking the pipeline.
    pub fn has_gpu_timer(&self) -> bool {
        self.timer.is_some()
    }
}

pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    globals_layout: wgpu::BindGroupLayout,
    present_params_layout: wgpu::BindGroupLayout,
    tex_layout: wgpu::BindGroupLayout,
    present_layout: wgpu::PipelineLayout,
    blit_shader: wgpu::ShaderModule,
    raymarch: wgpu::RenderPipeline,
    slab: wgpu::RenderPipeline,
    splat_field: wgpu::RenderPipeline,
    splat_compose: wgpu::RenderPipeline,
    mip: wgpu::RenderPipeline,
    present: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    linear: wgpu::Sampler,
    trilinear: wgpu::Sampler,
}

fn color_target(format: wgpu::TextureFormat, blend: Option<wgpu::BlendState>) -> [Option<wgpu::ColorTargetState>; 1] {
    [Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })]
}

impl Renderer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Renderer {
        let common = include_str!("shaders/common.wgsl");
        let module = |label: &str, src: &str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(format!("{common}\n{src}").into()),
            })
        };
        let raymarch_shader = module("raymarch", include_str!("shaders/raymarch.wgsl"));
        let slab_shader = module("slab", include_str!("shaders/slab.wgsl"));
        let splat_shader = module("splat", include_str!("shaders/splat.wgsl"));
        let blit_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("blit"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/blit.wgsl").into()),
        });

        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(std::mem::size_of::<Globals>() as u64),
                },
                count: None,
            }],
        });
        let present_params_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("present params"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(std::mem::size_of::<PresentParams>() as u64),
                },
                count: None,
            }],
        });
        let tex_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("texture"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let layout = |label: &str, groups: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: groups,
                immediate_size: 0,
            })
        };
        let scene_layout = layout("scene", &[Some(&globals_layout)]);
        let compose_layout = layout("compose", &[Some(&globals_layout), Some(&tex_layout)]);
        let mip_layout = layout("mip", &[Some(&tex_layout)]);
        let present_layout = layout("present", &[Some(&tex_layout), Some(&present_params_layout)]);

        // A full-screen pass: one triangle, no vertex buffers, no blending.
        let fullscreen = |label: &str,
                          layout: &wgpu::PipelineLayout,
                          shader: &wgpu::ShaderModule,
                          vs: &str,
                          fs: &str,
                          format: wgpu::TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: shader,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &color_target(format, None),
                }),
                multiview_mask: None,
                cache: None,
            })
        };

        let raymarch = fullscreen("raymarch", &scene_layout, &raymarch_shader, "vs_full", "fs_main", SCENE_FORMAT);
        let slab = fullscreen("slab", &scene_layout, &slab_shader, "vs_full", "fs_main", SCENE_FORMAT);
        let splat_compose = fullscreen("splat compose", &compose_layout, &splat_shader, "vs_full", "fs_compose", SCENE_FORMAT);
        let mip = fullscreen("mip", &mip_layout, &blit_shader, "vs_blit", "fs_mip", FIELD_FORMAT);

        let additive = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let splat_field = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("splat field"),
            layout: Some(&scene_layout),
            vertex: wgpu::VertexState {
                module: &splat_shader,
                entry_point: Some("vs_splat"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: INSTANCE_SIZE,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &[
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 0, shader_location: 0 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32, offset: 16, shader_location: 1 },
                    ],
                })],
            },
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &splat_shader,
                entry_point: Some("fs_splat"),
                compilation_options: Default::default(),
                targets: &color_target(FIELD_FORMAT, Some(wgpu::BlendState { color: additive, alpha: additive })),
            }),
            multiview_mask: None,
            cache: None,
        });

        let sampler = |label: &str, mip: wgpu::MipmapFilterMode| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(label),
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                address_mode_w: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: mip,
                ..Default::default()
            })
        };

        Renderer {
            device: device.clone(),
            queue: queue.clone(),
            globals_layout,
            present_params_layout,
            tex_layout,
            present_layout,
            blit_shader,
            raymarch,
            slab,
            splat_field,
            splat_compose,
            mip,
            present: HashMap::new(),
            linear: sampler("linear", wgpu::MipmapFilterMode::Nearest),
            trilinear: sampler("trilinear", wgpu::MipmapFilterMode::Linear),
        }
    }

    pub fn create_view(&self) -> View {
        let globals = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &self.globals_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() }],
        });
        let present_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("present params"),
            size: std::mem::size_of::<PresentParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let present_bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("present params"),
            layout: &self.present_params_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: present_buf.as_entire_binding() }],
        });
        let instances = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("splat instances"),
            size: MAX_PARTICLES as u64 * INSTANCE_SIZE,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let timer = if self.device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            let queries = self.device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("frame timer"),
                ty: wgpu::QueryType::Timestamp,
                count: 2,
            });
            let resolve = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("timer resolve"),
                size: 16,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            });
            let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("timer readback"),
                size: 16,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            Some(GpuTimer {
                queries,
                resolve,
                readback,
                period_ns: f64::from(self.queue.get_timestamp_period()),
                state: Arc::new(AtomicU8::new(TIMER_IDLE)),
            })
        } else {
            None
        };
        View {
            globals,
            globals_bind,
            present_buf,
            present_bind,
            instances,
            instance_data: vec![0.0; MAX_PARTICLES * 5],
            scene: None,
            field: None,
            timer,
        }
    }

    /// Non-blocking check for a finished hardware GPU timestamp probe.
    pub fn poll_gpu_ms(&self, view: &mut View) -> Option<f32> {
        let timer = view.timer.as_mut()?;
        let _ = self.device.poll(wgpu::PollType::Poll);
        match timer.state.load(Ordering::Acquire) {
            TIMER_READY => {
                let ms = timer.readback.get_mapped_range(..).ok().map(|data| {
                    let ticks: &[u64] = bytemuck::cast_slice(&data);
                    let dt = ticks[1].saturating_sub(ticks[0]);
                    (dt as f64 * timer.period_ns * 1e-6) as f32
                });
                timer.readback.unmap();
                timer.state.store(TIMER_IDLE, Ordering::Release);
                ms
            }
            TIMER_FAILED => {
                timer.state.store(TIMER_IDLE, Ordering::Release);
                None
            }
            _ => None,
        }
    }

    fn tex_bind(&self, view: &wgpu::TextureView, sampler: &wgpu::Sampler) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.tex_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
            ],
        })
    }

    fn ensure_scene(&self, view: &mut View, w: u32, h: u32) {
        if view.scene.as_ref().is_some_and(|s| s.w == w && s.h == h) {
            return;
        }
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("scene"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SCENE_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let tv = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind = self.tex_bind(&tv, &self.linear);
        view.scene = Some(SceneTarget { w, h, view: tv, bind });
    }

    fn ensure_field(&self, view: &mut View, w: u32, h: u32) {
        if view.field.as_ref().is_some_and(|f| f.w == w && f.h == h) {
            return;
        }
        // Mips down to about 4 texels on the short side; the wide blur never needs more.
        let mips = (32 - (w.min(h) / 4).max(1).leading_zeros()).clamp(1, 9);
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("field"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: mips,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FIELD_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let levels: Vec<wgpu::TextureView> = (0..mips)
            .map(|l| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    base_mip_level: l,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let level_binds = levels.iter().map(|v| self.tex_bind(v, &self.linear)).collect();
        let all = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind = self.tex_bind(&all, &self.trilinear);
        view.field = Some(FieldTarget { w, h, levels, level_binds, bind });
    }

    fn present_pipeline(&mut self, format: wgpu::TextureFormat) {
        if self.present.contains_key(&format) {
            return;
        }
        let fs = if format.is_srgb() { "fs_present_srgb" } else { "fs_present" };
        let pipeline = self.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("present"),
            layout: Some(&self.present_layout),
            vertex: wgpu::VertexState {
                module: &self.blit_shader,
                entry_point: Some("vs_blit"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &self.blit_shader,
                entry_point: Some(fs),
                compilation_options: Default::default(),
                targets: &color_target(format, None),
            }),
            multiview_mask: None,
            cache: None,
        });
        self.present.insert(format, pipeline);
    }

    fn globals(frame: &Frame, p: &Params, w: u32, h: u32, alpha: f32) -> Globals {
        let d = &frame.derived;
        let px = 2.0 * frame.ay / h as f32;
        let n = frame.n.min(MAX_BALLS);
        let mut g: Globals = bytemuck::Zeroable::zeroed();
        g.res = [w as f32, h as f32];
        g.ext = [frame.ax, frame.ay];
        g.col_a = v4(d.col_a);
        g.col_b = v4(d.col_b);
        g.bg_top = v4(d.bg_top);
        g.bg_bot = v4(d.bg_bot);
        g.rim_col = v4(d.rim_col);
        g.light_col = v4(d.light_col);
        g.halo_col = v4(d.halo_col);
        g.env_lo = v4(d.env_lo);
        g.env_hi = v4(d.env_hi);
        g.light = v4(frame.light);
        g.mat_a = d.mat_a;
        g.mat_b = d.mat_b;
        g.mat_c = d.mat_c;
        g.mat_d = d.mat_d;
        g.back = frame.back;
        // The far layer's lengths follow the camera's magnification of it.
        let bs = frame.back_scale.max(0.01);
        g.back_a = [(p.back_blur * bs).max(1.5 * px), p.back_fog, 6.0 / (p.back_size.max(0.05) * bs), (p.back_blur / 0.12).min(1.0)];
        g.post = [frame.derived.brightness, 0.0, 0.0, 0.0];
        g.back_off = frame.back_off;
        g.cam_off = frame.cam_off;
        g.color_mode = d.color_mode;
        g.back_n = frame.back_n as u32;
        g.count = n as u32;
        g.balls[..n].copy_from_slice(&frame.pos[..n]);
        for i in 0..n {
            let r = frame.pos[i][3].max(1e-4);
            let big_r = r * alpha;
            let inv_r2 = 1.0 / (big_r * big_r);
            let inv_r3 = inv_r2 / big_r;
            g.heat[i] = [frame.heat[i], big_r, inv_r2, inv_r3];
        }
        g
    }

    /// Draw one frame at `internal` resolution and scale it onto `target`.
    pub fn render(
        &mut self,
        view: &mut View,
        frame: &Frame,
        p: &Params,
        internal: (u32, u32),
        target: &wgpu::TextureView,
        target_format: wgpu::TextureFormat,
    ) {
        self.render_ex(view, frame, p, internal, target, target_format, false);
    }

    /// Draw one frame, optionally recording non-blocking GPU timestamp queries
    /// when `measure` is true and the view's timer is idle.
    #[allow(clippy::too_many_arguments)]
    pub fn render_ex(
        &mut self,
        view: &mut View,
        frame: &Frame,
        p: &Params,
        internal: (u32, u32),
        target: &wgpu::TextureView,
        target_format: wgpu::TextureFormat,
        measure: bool,
    ) {
        let (w, h) = (internal.0.max(1), internal.1.max(1));
        self.ensure_scene(view, w, h);
        self.present_pipeline(target_format);

        let target_size = target.texture().size();
        let upscale = if target_size.width > w || target_size.height > h { 1.0 } else { 0.0 };

        let engine = p.effective_engine();
        let blend = p.blend.clamp(0.0, 1.0);
        // Support radius multiplier shared by Raymarch and Slab (Wyvill cubic field):
        // blend 0 -> 1.32 (crisp spheres with small smooth fillet)
        // blend 0.55 -> 1.94 (volume-conserving liquid necks)
        // blend 1.0 -> 2.45 (long stretchy necks without global cluster bloat)
        let alpha = 1.32 + 1.13 * blend;
        let t_cbrt = 1.0 - 1.0 / (alpha * alpha);
        let thresh = t_cbrt * t_cbrt * t_cbrt;
        let g_lone = (1.0 - (1.42 * 1.42) / (alpha * alpha)).max(0.0);
        let f_lone = g_lone * g_lone * g_lone;

        let mut g = Self::globals(frame, p, w, h, alpha);
        let mut field_levels = 0usize;
        match engine {
            EngineKind::Raymarch => {
                let zoom = frame.view_scale.max(0.01);
                g.e0 = [thresh, t_cbrt, p.cam_dist, alpha];
                g.e1 = [zoom, f_lone, 0.0, 0.0];
                g.steps = p.steps.max(1.0) as u32;
            }
            EngineKind::Slab => {
                let zoom = frame.view_scale.max(0.01);
                g.e0 = [thresh, t_cbrt, 0.0, alpha];
                g.e1 = [zoom, f_lone, 0.0, 0.0];
                g.steps = if p.steps >= 28.0 { 3 } else { 2 };
            }
            EngineKind::Splat => {
                let tw = ((w as f32 * p.field_scale).round() as u32).max(16);
                let th = ((h as f32 * p.field_scale).round() as u32).max(16);
                self.ensure_field(view, tw, th);
                let s = 1.3 + blend; // sprite radius / ball radius; larger = gooier
                let s_thresh = (1.0 - 1.0 / (s * s)).powi(3); // density where a lone ball has exactly its radius
                let tex_world = 2.0 * frame.ay / th as f32;
                let top = view.field.as_ref().map(|f| f.levels.len() - 1).unwrap_or(0);
                // Blur over roughly a quarter of the short screen side.
                let zoom = frame.view_scale.max(0.01);
                let lod = (0.22 * zoom / tex_world).log2().clamp(0.0, top as f32);
                field_levels = lod.ceil() as usize;
                g.e0 = [tw as f32, th as f32, tex_world, s_thresh];
                g.e1 = [SPLAT_KZ / zoom, SPLAT_Z_AMOUNT, zoom, lod];
                g.e2 = [SPLAT_BULGE, s, 0.0, 0.0];
            }
        }
        let pp = PresentParams { res: [w as f32, h as f32], brightness: frame.derived.brightness, upscale };
        self.queue.write_buffer(&view.globals, 0, bytemuck::bytes_of(&g));
        self.queue.write_buffer(&view.present_buf, 0, bytemuck::bytes_of(&pp));

        let do_time = measure && view.timer.as_ref().is_some_and(|t| t.state.load(Ordering::Acquire) == TIMER_IDLE);
        let queries = do_time.then(|| &view.timer.as_ref().unwrap().queries);

        let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frame") });
        let pass = |enc: &mut wgpu::CommandEncoder,
                    label: &'static str,
                    target: &wgpu::TextureView,
                    clear: bool,
                    ts_begin: Option<u32>,
                    ts_end: Option<u32>|
         -> wgpu::RenderPass<'static> {
            let load = if clear {
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
            } else {
                // Safety: every full-screen pass overwrites 100% of the render target.
                wgpu::LoadOp::DontCare(unsafe { wgpu::LoadOpDontCare::enabled() })
            };
            let timestamp_writes = match (queries, ts_begin, ts_end) {
                (Some(query_set), b, e) if b.is_some() || e.is_some() => {
                    Some(wgpu::RenderPassTimestampWrites { query_set, beginning_of_pass_write_index: b, end_of_pass_write_index: e })
                }
                _ => None,
            };
            enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes,
                occlusion_query_set: None,
                multiview_mask: None,
            })
            .forget_lifetime()
        };

        let scene = view.scene.as_ref().expect("scene target exists");
        if engine == EngineKind::Splat {
            let field = view.field.as_ref().expect("field target exists");
            let n = frame.n.min(MAX_PARTICLES);
            for i in 0..n {
                view.instance_data[i * 5..i * 5 + 4].copy_from_slice(&frame.pos[i]);
                view.instance_data[i * 5 + 4] = frame.heat[i];
            }
            if n > 0 {
                self.queue.write_buffer(&view.instances, 0, bytemuck::cast_slice(&view.instance_data[..n * 5]));
            }
            {
                let mut rp = pass(&mut enc, "splat field", &field.levels[0], true, Some(0), None);
                if n > 0 {
                    rp.set_pipeline(&self.splat_field);
                    rp.set_bind_group(0, &view.globals_bind, &[]);
                    rp.set_vertex_buffer(0, view.instances.slice(..n as u64 * INSTANCE_SIZE));
                    rp.draw(0..4, 0..n as u32);
                }
            }
            // The field is small, so its mip chain is cheap; it stands in for a wide blur.
            for l in 1..=field_levels.min(field.levels.len() - 1) {
                let mut rp = pass(&mut enc, "field mip", &field.levels[l], false, None, None);
                rp.set_pipeline(&self.mip);
                rp.set_bind_group(0, &field.level_binds[l - 1], &[]);
                rp.draw(0..3, 0..1);
            }
            let mut rp = pass(&mut enc, "splat compose", &scene.view, false, None, None);
            rp.set_pipeline(&self.splat_compose);
            rp.set_bind_group(0, &view.globals_bind, &[]);
            rp.set_bind_group(1, &field.bind, &[]);
            rp.draw(0..3, 0..1);
        } else {
            let mut rp = pass(&mut enc, "scene", &scene.view, false, Some(0), None);
            rp.set_pipeline(if engine == EngineKind::Raymarch { &self.raymarch } else { &self.slab });
            rp.set_bind_group(0, &view.globals_bind, &[]);
            rp.draw(0..3, 0..1);
        }
        {
            let mut rp = pass(&mut enc, "present", target, false, None, Some(1));
            rp.set_pipeline(&self.present[&target_format]);
            rp.set_bind_group(0, &scene.bind, &[]);
            rp.set_bind_group(1, &view.present_bind, &[]);
            rp.draw(0..3, 0..1);
        }
        if do_time {
            let timer = view.timer.as_ref().unwrap();
            enc.resolve_query_set(&timer.queries, 0..2, &timer.resolve, 0);
            enc.copy_buffer_to_buffer(&timer.resolve, 0, &timer.readback, 0, 16);
        }
        self.queue.submit([enc.finish()]);
        if do_time {
            let timer = view.timer.as_ref().unwrap();
            timer.state.store(TIMER_PENDING, Ordering::Release);
            let st = timer.state.clone();
            timer.readback.map_async(wgpu::MapMode::Read, .., move |res| {
                st.store(if res.is_ok() { TIMER_READY } else { TIMER_FAILED }, Ordering::Release);
            });
        }
    }

    /// Render a frame and read it back as tightly packed RGBA8, `out` pixels in
    /// size. For tests and the snapshot tool; far too slow for anything live.
    pub fn snapshot(&mut self, view: &mut View, frame: &Frame, p: &Params, internal: (u32, u32), out: (u32, u32)) -> Vec<u8> {
        let (w, h) = out;
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("snapshot"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let tv = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.render(view, frame, p, internal, &tv, format);

        let row = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("snapshot readback"),
            size: (row * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("readback") });
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.queue.submit([enc.finish()]);
        buffer.map_async(wgpu::MapMode::Read, .., |r| r.expect("snapshot buffer maps"));
        self.device.poll(wgpu::PollType::wait_indefinitely()).expect("device poll");
        let data = buffer.get_mapped_range(..).expect("mapped range");
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            let start = (y * row) as usize;
            out.extend_from_slice(&data[start..start + (w * 4) as usize]);
        }
        out
    }
}
