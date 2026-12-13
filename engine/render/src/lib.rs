//! wgpu renderer for the Metaballs wallpaper.
//!
//! One `Renderer` holds the pipelines for a device. Each output (a monitor, a
//! preview pane, a snapshot) has a `View` with its own uniforms and off-screen
//! targets. When scaling, render into a linear HDR texture and apply a cubic
//! B-spline filter during presentation. At matching sizes, render directly to
//! plain 8-bit targets. Both paths use the same highlight rolloff and dithering.
//!
//! The shaders in `shaders/` are ports of the lab's GLSL; see the comments
//! there for how each renderer works.

use metaballs_core::scene::{MAX_BALLS, MAX_PARTICLES};
use metaballs_core::{EngineKind, Frame, Params};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

mod gpu;
pub mod output;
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

/// Keep the depth-weighted density finite even when every sprite overlaps
/// in an RGBA16F texel. Subtracting a common exponent cancels in the
/// gradient; soften the depth maximum only when the whole range won't fit.
fn splat_depth(balls: &[[f32; 4]], zoom: f32) -> (f32, f32) {
    let (near, far) = balls.iter().fold((f32::NEG_INFINITY, f32::INFINITY), |(hi, lo), b| (hi.max(b[2]), lo.min(b[2])));
    let default_k = SPLAT_KZ / zoom;
    if balls.is_empty() || (near * default_k <= 3.0 && far * default_k >= -6.5) {
        return (default_k, 0.0);
    }
    // Leave room for additive blending and filter rounding. At the far
    // end, density at the silhouette should still be normal in half float.
    let upper = (32768.0 / balls.len() as f32).ln();
    let lower = -6.5;
    let k = default_k.min((upper - lower) / (near - far).max(1e-5));
    let offset = (near * k - upper).max(0.0).min(far * k - lower);
    (k, offset)
}

/// Mirrors `Globals` in shaders/common.wgsl.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Globals {
    // Shared prefix with PresentParams in blit.wgsl. All full-screen passes use
    // the same uniform upload and bind group, including the final upscale.
    post: [f32; 4],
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
    balls: [[f32; 4]; MAX_BALLS],
    /// x = heat, y = support radius R, z = 1/R^2, w = 6/R
    heat: [[f32; 4]; MAX_BALLS],
    // Columns followed by rows, 64 strips each, four bitsets per vec4.
    strips: [[u32; 4]; 32],
}

impl Globals {
    /// Small scenes can compile the march without any dynamic ball
    /// indexing. Bound the longest possible ray segment by the distance
    /// between the two outermost support points, including a single
    /// sphere's diameter. Preserve the variable stride for long rays.
    fn fixed_count(&self) -> u32 {
        if self.count == 0 || self.count > 3 {
            return 0;
        }
        let n = self.count as usize;
        let min_radius = self.balls[..n].iter().map(|b| b[3]).fold(f32::INFINITY, f32::min);
        // Same budget as long_ray in raymarch.wgsl.
        let limit = min_radius * 0.65 * self.steps.max(24) as f32;
        for i in 0..n {
            for j in i..n {
                let room = limit - self.heat[i][1] - self.heat[j][1];
                let delta = |k: usize| self.balls[i][k] - self.balls[j][k];
                if room <= 0.0 || delta(0).powi(2) + delta(1).powi(2) + delta(2).powi(2) >= room * room {
                    return 0;
                }
            }
        }
        self.count
    }

    /// Conservative screen bounds for each finite support. Intersecting two
    /// strip masks gives the candidates for any pixel in two uniform loads.
    fn bin_supports(&mut self) {
        let camera = self.e0[2]; // zero for the orthographic slab
        for i in 0..self.count as usize {
            let b = self.balls[i];
            let r = self.heat[i][1];
            for axis in 0..2 {
                let (mut lo, mut hi) = (b[axis] - r, b[axis] + r);
                if camera > 0.0 {
                    let z = camera - b[2];
                    if z <= r {
                        // The support reaches the camera plane.
                        lo = -self.ext[axis];
                        hi = self.ext[axis];
                    } else {
                        // Project the bounding box at both near and far depth.
                        let eye = self.cam_off[axis];
                        let near = camera / (z - r);
                        let far = camera / (z + r);
                        lo = eye + (lo - eye) * if lo < eye { near } else { far };
                        hi = eye + (hi - eye) * if hi > eye { near } else { far };
                    }
                }
                let bin = |x: f32| ((x / self.ext[axis] + 1.0) * 32.0).clamp(0.0, 63.0) as usize;
                for k in bin(lo)..=bin(hi) {
                    self.strips[axis * 16 + k / 4][k % 4] |= 1 << i;
                }
            }
        }
    }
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

/// Pass timings are only requested by an explicit diagnostic recording.
/// Total covers the whole command sequence, including gaps between passes.
#[derive(Clone, Copy, Debug, Default)]
pub struct GpuTimes {
    pub total_ns: u64,
    pub passes_ns: Option<[u64; 3]>,
}

/// Non-blocking hardware GPU timer using `TIMESTAMP_QUERY`. Never stalls the pipeline.
struct GpuTimer {
    queries: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readback: wgpu::Buffer,
    period_ns: f64,
    count: u32,
    state: Arc<AtomicU8>,
}

/// Per-output GPU state.
pub struct View {
    globals: wgpu::Buffer,
    globals_bind: wgpu::BindGroup,
    instances: wgpu::Buffer,
    instance_data: Vec<f32>,
    internal: (u32, u32),
    scene: Option<SceneTarget>,
    background: Option<SceneTarget>,
    field: Option<FieldTarget>,
    timer: Option<GpuTimer>,
    detailed: bool,
}

impl View {
    pub fn set_detailed_timing(&mut self, enabled: bool) {
        self.detailed = enabled;
    }

    /// Internal resolution of the last frame drawn.
    pub fn internal_size(&self) -> (u32, u32) {
        self.internal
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
    tex_layout: wgpu::BindGroupLayout,
    present_layout: wgpu::PipelineLayout,
    blit_shader: wgpu::ShaderModule,
    background: SceneShader,
    raymarch: SceneShader,
    slab: SceneShader,
    splat_field: wgpu::RenderPipeline,
    splat_compose: SceneShader,
    mip: wgpu::RenderPipeline,
    present: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    linear: wgpu::Sampler,
    trilinear: wgpu::Sampler,
}

fn color_target(format: wgpu::TextureFormat, blend: Option<wgpu::BlendState>) -> [Option<wgpu::ColorTargetState>; 1] {
    [Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })]
}

// A full-screen pass: one triangle, no vertex buffers, no blending.
#[allow(clippy::too_many_arguments)]
fn fullscreen(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    vs: &str,
    fs: &str,
    format: wgpu::TextureFormat,
    constants: &[(&str, f64)],
) -> wgpu::RenderPipeline {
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
            compilation_options: wgpu::PipelineCompilationOptions { constants, ..Default::default() },
            targets: &color_target(format, None),
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// Compile only the engine/target combinations this device actually draws.
struct SceneShader {
    name: &'static str,
    module: wgpu::ShaderModule,
    layout: wgpu::PipelineLayout,
    pipelines: HashMap<(wgpu::TextureFormat, u32), wgpu::RenderPipeline>,
}

impl SceneShader {
    fn new(name: &'static str, module: wgpu::ShaderModule, layout: &wgpu::PipelineLayout) -> Self {
        Self { name, module, layout: layout.clone(), pipelines: HashMap::new() }
    }

    fn pipeline(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat, fixed_count: u32) -> &wgpu::RenderPipeline {
        self.pipelines.entry((format, fixed_count)).or_insert_with(|| {
            let fs = if format == SCENE_FORMAT { "fs_scene" } else { "fs_direct" };
            let count = [("FIXED_COUNT", f64::from(fixed_count))];
            let constants = if fixed_count == 0 { &[][..] } else { &count[..] };
            fullscreen(device, self.name, &self.layout, &self.module, "vs_full", fs, format, constants)
        })
    }
}

impl Renderer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Renderer {
        let display = include_str!("shaders/display.wgsl");
        let common = include_str!("shaders/common.wgsl");
        let module = |label: &str, src: &str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(format!("{display}\n{common}\n{src}").into()),
            })
        };
        let background_shader = module("background", include_str!("shaders/background.wgsl"));
        let raymarch_shader = module("raymarch", concat!(include_str!("shaders/foreground.wgsl"), "\n", include_str!("shaders/raymarch.wgsl")));
        let slab_shader = module("slab", concat!(include_str!("shaders/foreground.wgsl"), "\n", include_str!("shaders/slab.wgsl")));
        let splat_shader = module("splat", include_str!("shaders/splat.wgsl"));
        let blit_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("blit"),
            source: wgpu::ShaderSource::Wgsl(format!("{display}\n{}", include_str!("shaders/blit.wgsl")).into()),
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
        let present_layout = layout("present", &[Some(&tex_layout), Some(&globals_layout)]);

        let background = SceneShader::new("background", background_shader, &scene_layout);
        let raymarch = SceneShader::new("raymarch", raymarch_shader, &compose_layout);
        let slab = SceneShader::new("slab", slab_shader, &compose_layout);
        let splat_compose = SceneShader::new("splat compose", splat_shader.clone(), &compose_layout);
        let mip = fullscreen(device, "mip", &mip_layout, &blit_shader, "vs_blit", "fs_mip", FIELD_FORMAT, &[]);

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
            tex_layout,
            present_layout,
            blit_shader,
            background,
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
                count: 6,
            });
            let resolve = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("timer resolve"),
                size: 6 * 8,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            });
            let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("timer readback"),
                size: 6 * 8,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            Some(GpuTimer {
                queries,
                resolve,
                readback,
                period_ns: f64::from(self.queue.get_timestamp_period()),
                count: 0,
                state: Arc::new(AtomicU8::new(TIMER_IDLE)),
            })
        } else {
            None
        };
        View {
            globals,
            globals_bind,
            instances,
            instance_data: vec![0.0; MAX_PARTICLES * 5],
            internal: (0, 0),
            scene: None,
            background: None,
            field: None,
            timer,
            detailed: false,
        }
    }

    /// Non-blocking check for a finished hardware GPU timestamp probe.
    pub fn poll_gpu_ms(&self, view: &mut View) -> Option<f32> {
        self.poll_gpu_times(view).map(|t| t.total_ns as f32 * 1e-6)
    }

    pub fn poll_gpu_times(&self, view: &mut View) -> Option<GpuTimes> {
        let timer = view.timer.as_mut()?;
        if timer.state.load(Ordering::Acquire) == TIMER_PENDING {
            let _ = self.device.poll(wgpu::PollType::Poll);
        }
        match timer.state.load(Ordering::Acquire) {
            TIMER_READY => {
                let sample = timer.readback.get_mapped_range(..).ok().map(|data| {
                    let ticks: &[u64] = bytemuck::cast_slice(&data);
                    let ns = |i: usize, j: usize| (ticks[j].saturating_sub(ticks[i]) as f64 * timer.period_ns).round() as u64;
                    GpuTimes {
                        total_ns: ns(0, timer.count as usize - 1),
                        passes_ns: (timer.count > 2).then(|| [ns(0, 1), ns(2, 3), if timer.count == 6 { ns(4, 5) } else { 0 }]),
                    }
                });
                timer.readback.unmap();
                timer.state.store(TIMER_IDLE, Ordering::Release);
                sample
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

    fn ensure_target(&self, slot: &mut Option<SceneTarget>, name: &str, w: u32, h: u32) {
        if slot.as_ref().is_some_and(|s| s.w == w && s.h == h) {
            return;
        }
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(name),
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
        *slot = Some(SceneTarget { w, h, view: tv, bind });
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
        let pipeline = fullscreen(&self.device, "present", &self.present_layout, &self.blit_shader, "vs_blit", fs, format, &[]);
        self.present.insert(format, pipeline);
    }

    fn globals(frame: &Frame, p: &Params, w: u32, h: u32, alpha: f32) -> Globals {
        let d = &frame.derived;
        let px = 2.0 * frame.ay / h as f32;
        // The splat path carries positions and heat in its instance buffer.
        let n = if p.effective_engine() == EngineKind::Splat { 0 } else { frame.n.min(MAX_BALLS) };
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
        g.post = [frame.derived.brightness, 0.0, 1.0 / w as f32, 1.0 / h as f32];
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
            g.heat[i] = [frame.heat[i], big_r, inv_r2, 6.0 / big_r];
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
    /// when `measure` is true and the view's timer is idle. Returns whether a query started.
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
    ) -> bool {
        let (w, h) = (internal.0.max(1), internal.1.max(1));
        view.internal = (w, h);
        let size = target.texture().size();
        let direct = (size.width, size.height) == (w, h)
            && matches!(target_format, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm);
        if direct {
            view.scene = None;
        } else {
            self.ensure_target(&mut view.scene, "scene", w, h);
            self.present_pipeline(target_format);
        }

        let engine = p.effective_engine();
        if engine != EngineKind::Splat {
            // Only the soft effects are downsampled. Keep at least half the
            // scene resolution for small windows or unusually sharp backdrops.
            let divisor = if w.min(h) < 480 || p.back_blur < 0.06 { 2 } else { 3 };
            self.ensure_target(&mut view.background, "background", w.div_ceil(divisor), h.div_ceil(divisor));
            view.field = None;
        } else {
            view.background = None;
        }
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
        g.post[1] = if size.width > w || size.height > h { 1.0 } else { 0.0 };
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
                let (kz, offset) = splat_depth(&frame.pos[..frame.n.min(MAX_PARTICLES)], zoom);
                g.e1 = [kz, SPLAT_Z_AMOUNT, zoom, lod];
                g.e2 = [SPLAT_BULGE, s, offset, 0.0];
            }
        }
        let fixed_count = if engine == EngineKind::Raymarch { g.fixed_count() } else { 0 };
        if engine != EngineKind::Splat && fixed_count == 0 {
            g.bin_supports();
        }
        self.queue.write_buffer(&view.globals, 0, bytemuck::bytes_of(&g));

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

        let scene_target = view.scene.as_ref().map_or(target, |s| &s.view);
        let shader = match engine {
            EngineKind::Raymarch => &mut self.raymarch,
            EngineKind::Slab => &mut self.slab,
            EngineKind::Splat => &mut self.splat_compose,
        };
        let pipeline = shader.pipeline(&self.device, if direct { target_format } else { SCENE_FORMAT }, fixed_count);
        // The normal budget probe uses just the first and last timestamp.
        // During capture also bracket background/field, shading and upscale.
        let detail = do_time && view.detailed;
        let scene_begin = detail.then_some(2);
        let scene_end = if detail { Some(3) } else { direct.then_some(1) };
        let field_end = detail.then_some(1);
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
                let end = if field_levels == 0 { field_end } else { None };
                let mut rp = pass(&mut enc, "splat field", &field.levels[0], true, Some(0), end);
                if n > 0 {
                    rp.set_pipeline(&self.splat_field);
                    rp.set_bind_group(0, &view.globals_bind, &[]);
                    rp.set_vertex_buffer(0, view.instances.slice(..n as u64 * INSTANCE_SIZE));
                    rp.draw(0..4, 0..n as u32);
                }
            }
            // The field is small, so its mip chain is cheap; it stands in for a wide blur.
            for l in 1..=field_levels.min(field.levels.len() - 1) {
                let end = if l == field_levels { field_end } else { None };
                let mut rp = pass(&mut enc, "field mip", &field.levels[l], false, None, end);
                rp.set_pipeline(&self.mip);
                rp.set_bind_group(0, &field.level_binds[l - 1], &[]);
                rp.draw(0..3, 0..1);
            }
            let mut rp = pass(&mut enc, "splat compose", scene_target, false, scene_begin, scene_end);
            rp.set_pipeline(pipeline);
            rp.set_bind_group(0, &view.globals_bind, &[]);
            rp.set_bind_group(1, &field.bind, &[]);
            rp.draw(0..3, 0..1);
        } else {
            let bg = view.background.as_ref().unwrap();
            {
                let mut rp = pass(&mut enc, "background", &bg.view, false, Some(0), field_end);
                rp.set_pipeline(self.background.pipeline(&self.device, SCENE_FORMAT, 0));
                rp.set_bind_group(0, &view.globals_bind, &[]);
                rp.draw(0..3, 0..1);
            }
            let mut rp = pass(&mut enc, "scene", scene_target, false, scene_begin, scene_end);
            rp.set_bind_group(1, &bg.bind, &[]);
            rp.set_pipeline(pipeline);
            rp.set_bind_group(0, &view.globals_bind, &[]);
            rp.draw(0..3, 0..1);
        }
        if let Some(scene) = &view.scene {
            let mut rp = pass(&mut enc, "present", target, false, detail.then_some(4), Some(if detail { 5 } else { 1 }));
            rp.set_pipeline(&self.present[&target_format]);
            rp.set_bind_group(0, &scene.bind, &[]);
            rp.set_bind_group(1, &view.globals_bind, &[]);
            rp.draw(0..3, 0..1);
        }
        let count = match (detail, direct) {
            (false, _) => 2,
            (true, true) => 4,
            (true, false) => 6,
        };
        if let Some(queries) = queries {
            let timer = view.timer.as_ref().unwrap();
            enc.resolve_query_set(queries, 0..count, &timer.resolve, 0);
            enc.copy_buffer_to_buffer(&timer.resolve, 0, &timer.readback, 0, 8 * u64::from(count));
        }
        self.queue.submit([enc.finish()]);
        if do_time {
            let timer = view.timer.as_mut().unwrap();
            timer.count = count;
            timer.state.store(TIMER_PENDING, Ordering::Release);
            let st = timer.state.clone();
            timer.readback.map_async(wgpu::MapMode::Read, .., move |res| {
                st.store(if res.is_ok() { TIMER_READY } else { TIMER_FAILED }, Ordering::Release);
            });
        }
        do_time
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

#[cfg(test)]
mod tests {
    use super::*;

    fn candidates(g: &Globals, x: f32, y: f32) -> u32 {
        let bin = |ndc: f32| ((ndc + 1.0) * 32.0).clamp(0.0, 63.0) as usize;
        let x = bin(x / g.ext[0]);
        let y = bin(y / g.ext[1]);
        g.strips[x / 4][x % 4] & g.strips[16 + y / 4][y % 4]
    }

    #[test]
    fn specialize_only_compact_scenes_with_a_safe_march_budget() {
        let mut g: Globals = bytemuck::Zeroable::zeroed();
        g.steps = 32;
        assert_eq!(g.fixed_count(), 0);
        for i in 0..3 {
            g.balls[i] = [i as f32 - 1.0, -0.5, 0.4, 0.6];
            g.heat[i][1] = 1.2;
            g.count += 1;
            assert_eq!(g.fixed_count(), g.count);
        }
        g.count = 4;
        assert_eq!(g.fixed_count(), 0);
        g.count = 3;
        g.balls[2][3] = 0.01;
        g.heat[2][1] = 0.02;
        assert_eq!(g.fixed_count(), 0, "shrinking pointer needs variable strides");
        g.count = 2;
        g.balls[0][2] = -12.0;
        assert_eq!(g.fixed_count(), 0, "far apart along the view axis");
    }

    #[test]
    fn splat_depth_fits_half_float_even_with_a_steep_camera() {
        let mut balls = vec![[0.0, 0.0, 0.1, 0.05]; MAX_PARTICLES];
        assert_eq!(splat_depth(&balls, 1.0), (SPLAT_KZ, 0.0));
        balls[0][2] = -1.6;
        balls[1][2] = 1.85;
        let (k, offset) = splat_depth(&balls, 0.5);
        assert!(k > 0.0);
        for b in &balls {
            let weight = (b[2] * k - offset).exp();
            assert!(weight * (MAX_PARTICLES as f32) < 65504.0);
            assert!(weight * 0.067 > 0.000061);
        }
    }

    #[test]
    fn strip_masks_keep_every_overlapping_support() {
        for camera in [0.0, 2.5, 5.0] {
            let mut g: Globals = bytemuck::Zeroable::zeroed();
            g.ext = [1.6, 1.0];
            g.cam_off = [0.45, -0.3];
            g.e0[2] = camera;
            g.count = MAX_BALLS as u32;
            for i in 0..MAX_BALLS {
                g.balls[i] = [(i % 6) as f32 * 0.8 - 2.0, (i / 6) as f32 * 0.8 - 1.2, (i % 4) as f32 - 1.25, 0.25];
                g.heat[i][1] = 0.5;
            }
            g.bin_supports();
            assert_ne!(candidates(&g, -0.5, 0.2), (1 << MAX_BALLS) - 1);
            // Probe inside each support, including off-screen points used for AO.
            for i in 0..MAX_BALLS {
                let b = g.balls[i];
                for dz in -4..=4 {
                    for dy in -4..=4 {
                        for dx in -4..=4 {
                            if dx * dx + dy * dy + dz * dz > 16 {
                                continue;
                            }
                            let project = |axis: usize, delta: i32| {
                                let v = b[axis] + delta as f32 / 8.0;
                                if camera == 0.0 {
                                    return v;
                                }
                                let eye = g.cam_off[axis];
                                eye + (v - eye) * camera / (camera - b[2] - dz as f32 / 8.0)
                            };
                            let mask = candidates(&g, project(0, dx), project(1, dy));
                            assert_ne!(mask & (1 << i), 0, "missing ball {i} at camera distance {camera}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn support_crossing_camera_plane_is_always_a_candidate() {
        let mut g: Globals = bytemuck::Zeroable::zeroed();
        g.ext = [1.0, 1.6];
        g.e0[2] = 2.5;
        g.count = 1;
        g.balls[0] = [1.0, -0.8, 2.4, 0.3];
        g.heat[0][1] = 0.6;
        g.bin_supports();
        assert!(g.strips.iter().flatten().all(|&bits| bits == 1));
    }
}
