//! What every host shares: one GPU context, and one `Output` per monitor or
//! window that owns the scene, the swapchain and the rules for how much to
//! render. The hosts (Windows wallpaper, Linux wallpaper, plain window) only
//! create windows, feed in the pointer and decide when a frame is due.

use metaballs_core::{Params, Scene};
use metaballs_render::{internal_size, Gpu, Renderer, View};
use std::time::Instant;

pub struct Engine {
    pub gpu: Gpu,
    pub renderer: Renderer,
}

impl Engine {
    pub fn new(gpu: Gpu) -> Engine {
        let renderer = Renderer::new(&gpu.device, &gpu.queue);
        Engine { gpu, renderer }
    }
}

/// Frames per second to aim for. `idle` is the time in seconds since the
/// pointer last touched the wallpaper.
pub fn target_fps(p: &Params, idle: f64, on_battery: bool, software: bool) -> f32 {
    let mut fps = if idle < 1.5 { p.fps.max(p.boost_fps) } else { p.fps };
    if p.auto_saver && on_battery {
        fps = fps.min(20.0);
    }
    if software {
        // No GPU (a virtual machine, a remote session): every pixel costs CPU time.
        fps = fps.min(SOFTWARE_FPS);
    }
    fps.clamp(1.0, 240.0)
}

/// Limits used when a software rasterizer stands in for the GPU. Rendering
/// then runs on every CPU core, so it gets a low frame rate, a much lower
/// resolution floor and its own budget.
const SOFTWARE_FPS: f32 = 10.0;
const SOFTWARE_MIN_SCALE: f32 = 0.15;
const SOFTWARE_BUDGET: f32 = 15.0;

/// What became of a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shown {
    Yes,
    /// The system says nobody can see the window; nothing was drawn.
    Hidden,
    /// The swapchain was unusable and has been set up again.
    Failed,
}

pub struct Output {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    view: View,
    pub scene: Scene,
    /// Size of the window in physical pixels. The swapchain is this size on a
    /// GPU. With a software rasterizer it is the internal render size instead,
    /// and the system compositor stretches it, which is far cheaper than
    /// scaling up ourselves.
    window: (u32, u32),
    software: bool,
    scale_factor: f32,
    /// Extra downscale chosen by the GPU budget, 0.5..1.
    adapt: f32,
    last_probe: Instant,
    /// Last measured GPU time for one frame, in milliseconds.
    pub gpu_ms: f32,
    pub frames: u64,
}

impl Output {
    pub fn new(engine: &Engine, surface: wgpu::Surface<'static>, width: u32, height: u32, scale_factor: f32, p: &Params) -> Output {
        let caps = surface.get_capabilities(&engine.gpu.adapter);
        // The shaders write display-ready values, so a plain (non-sRGB) format
        // avoids a conversion; the renderer copes with either.
        let format = caps.formats.iter().copied().find(|f| !f.is_srgb()).or(caps.formats.first().copied()).unwrap_or(wgpu::TextureFormat::Bgra8Unorm);
        let mut config = surface
            .get_default_config(&engine.gpu.adapter, width.max(1), height.max(1))
            .expect("the surface is supported by the adapter it was created for");
        config.format = format;
        // Wait for the display's refresh: no tearing and no wasted frames.
        config.present_mode = wgpu::PresentMode::Fifo;
        config.alpha_mode = if caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque) { wgpu::CompositeAlphaMode::Opaque } else { caps.alpha_modes[0] };
        surface.configure(&engine.gpu.device, &config);

        let mut scene = Scene::new(p);
        scene.set_size(width.max(1) as f32, height.max(1) as f32);
        Output {
            surface,
            config,
            view: engine.renderer.create_view(),
            scene,
            window: (width.max(1), height.max(1)),
            software: engine.gpu.software,
            scale_factor,
            // A software rasterizer starts small instead of stalling on the first frames.
            adapt: if engine.gpu.software { 0.25 } else { 1.0 },
            last_probe: Instant::now(),
            gpu_ms: 0.0,
            frames: 0,
        }
    }

    pub fn size(&self) -> (u32, u32) {
        self.window
    }

    pub fn internal(&self) -> (u32, u32) {
        self.view.internal_size()
    }

    pub fn scale(&self) -> f32 {
        self.adapt
    }

    pub fn resize(&mut self, engine: &Engine, width: u32, height: u32, scale_factor: f32) {
        let (w, h) = (width.max(1), height.max(1));
        self.scale_factor = scale_factor;
        if (w, h) != self.window {
            self.window = (w, h);
            self.scene.set_size(w as f32, h as f32);
            if !self.software {
                self.config.width = w;
                self.config.height = h;
                self.surface.configure(&engine.gpu.device, &self.config);
            }
        }
    }

    /// Advance the scene by `dt` seconds and draw it. `fps` is the current
    /// target, used to judge how busy the GPU is.
    pub fn frame(&mut self, engine: &mut Engine, p: &Params, dt: f32, now: f64, fps: f32) -> Shown {
        self.scene.advance(dt, now, p);

        let internal = internal_size(p, self.window.0, self.window.1, self.scale_factor, self.adapt);
        if self.software && internal != (self.config.width, self.config.height) {
            self.config.width = internal.0;
            self.config.height = internal.1;
            self.surface.configure(&engine.gpu.device, &self.config);
        }

        let texture = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => return Shown::Hidden,
            _ => {
                self.surface.configure(&engine.gpu.device, &self.config);
                return Shown::Failed;
            }
        };
        let target = texture.texture.create_view(&wgpu::TextureViewDescriptor::default());

        // Once a second, wait for the GPU to finish this frame and time it.
        // That is the only reliable way to learn the real cost without timer
        // queries, and one blocking frame a second is not noticeable.
        let probe = self.last_probe.elapsed().as_secs_f32() >= 1.0;
        let start = Instant::now();
        engine.renderer.render(&mut self.view, &self.scene.frame, p, internal, &target, self.config.format);
        if probe {
            let _ = engine.gpu.device.poll(wgpu::PollType::wait_indefinitely());
            self.gpu_ms = start.elapsed().as_secs_f32() * 1000.0;
            self.last_probe = Instant::now();
            self.adjust(p, fps);
        }
        engine.gpu.queue.present(texture);
        self.frames += 1;
        Shown::Yes
    }

    /// Same rule as the lab: keep the GPU under the budget (percent of each
    /// second spent rendering) by lowering the internal resolution, and creep
    /// back up when there is room.
    fn adjust(&mut self, p: &Params, fps: f32) {
        if !p.adaptive && !self.software {
            self.adapt = 1.0;
            return;
        }
        let (floor, budget) = if self.software { (SOFTWARE_MIN_SCALE, p.gpu_budget.max(SOFTWARE_BUDGET)) } else { (0.5, p.gpu_budget) };
        let busy = self.gpu_ms * fps / 10.0;
        if busy > budget * 1.1 && self.adapt > floor {
            // Cost follows the pixel count, which is the scale squared; go most
            // of the way in one step when far over, gently when close.
            let step = (budget / busy).sqrt().clamp(0.6, 0.9);
            self.adapt = (self.adapt * step).max(floor);
        } else if busy < budget * 0.6 && self.adapt < 1.0 {
            self.adapt = (self.adapt * 1.06).min(1.0);
        }
    }
}

/// Minimal log: lines go to stderr and to a file next to the config, which is
/// the only place to look when the program runs without a console. The
/// wallpaper writes `metaballs.log`, the settings window `settings.log`; the
/// previous run of each is kept with `.1` added.
pub mod log {
    use std::io::Write;
    use std::sync::Mutex;

    static FILE: Mutex<Option<std::fs::File>> = Mutex::new(None);

    pub fn init(name: &str) {
        let dir = crate::config::dir();
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("{name}.log"));
        let _ = std::fs::rename(&path, dir.join(format!("{name}.log.1")));
        if let Ok(f) = std::fs::File::create(path) {
            *FILE.lock().unwrap() = Some(f);
        }
        write(&format!("metaballs {} ({name})", env!("CARGO_PKG_VERSION")));
        std::panic::set_hook(Box::new(|info| write(&format!("panic: {info}"))));
    }

    pub fn write(line: &str) {
        eprintln!("{line}");
        if let Ok(mut guard) = FILE.lock() {
            if let Some(f) = guard.as_mut() {
                let _ = writeln!(f, "{line}");
                let _ = f.flush();
            }
        }
    }
}

#[macro_export]
macro_rules! info {
    ($($arg:tt)*) => { $crate::runner::log::write(&format!($($arg)*)) };
}
