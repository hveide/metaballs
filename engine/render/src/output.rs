//! What every host shares: one GPU context, and one `Output` per monitor,
//! window or Android surface that owns the scene, the swapchain and the rules
//! for how much to render. The hosts (Windows wallpaper, Android wallpaper,
//! plain window) only create surfaces, feed in the pointer and decide when a
//! frame is due.

use crate::{internal_size, Gpu, GpuTimes, Renderer, View};
use metaballs_core::{Params, Scene};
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
    let mut fps = if p.interaction_enabled() && idle < 1.5 { p.fps.max(p.boost_fps) } else { p.fps };
    if p.auto_saver && on_battery {
        fps = fps.min(20.0);
    }
    if software {
        // No GPU (a virtual machine, a remote session): every pixel costs CPU time.
        fps = fps.min(SOFTWARE_FPS);
    }
    fps.clamp(1.0, 240.0)
}

/// Stabilize simulation delta time when frames are hitting their target cadence.
/// OS waitable timers jitter by +/- 1-3 ms even when DWM scans out at exact
/// VBlanks; feeding raw wakeup jitter into slow metaballs makes motion feel
/// choppy even at a steady 30/30 or 60/60 fps. Within +/- 40% of the target
/// interval we step by the exact nominal cadence; outside that band (genuine
/// lag or resuming from pause) we track real elapsed time.
pub fn stabilize_dt(raw_dt: f64, fps: f32) -> f32 {
    let target = 1.0 / f64::from(fps.max(1.0));
    let dt = if (raw_dt - target).abs() <= target * 0.4 { target } else { raw_dt };
    dt.clamp(0.0, 0.1) as f32
}

/// Limits used when a software rasterizer stands in for the GPU. Rendering
/// then runs on every CPU core, so it gets a low frame rate, a much lower
/// resolution floor and its own budget.
const SOFTWARE_FPS: f32 = 10.0;
const SOFTWARE_MIN_SCALE: f32 = 0.15;
const SOFTWARE_BUDGET: f32 = 15.0;

const MIN_SCALE: f32 = 0.5;

/// What became of a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shown {
    Yes,
    /// The system says nobody can see the window; nothing was drawn.
    Hidden,
    /// The swapchain was unusable and has been set up again.
    Failed,
}

/// CPU wall durations for a single surface acquisition. A GPU sample
/// arrives asynchronously, so it carries the originating presentation number.
#[derive(Clone, Copy, Default, Debug)]
pub struct FrameTimings {
    pub configure_us: u64,
    pub acquire_us: u64,
    pub simulate_us: u64,
    pub submit_us: u64,
    pub fallback_wait_us: Option<u64>,
    pub present_us: u64,
    pub gpu: Option<(u64, GpuTimes)>,
}

/// A host may delegate upscaling only on surfaces that support stretching.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Upscaling {
    Cubic,
    Compositor,
    Adaptive,
}

#[derive(Debug)]
struct Upscaler {
    mode: Upscaling,
    floor_probes: u8,
}

impl Upscaler {
    fn new(mode: Upscaling) -> Self {
        Self { mode, floor_probes: 0 }
    }

    fn compositor(&self) -> bool {
        self.mode == Upscaling::Compositor || self.floor_probes >= 2
    }

    /// Count only ordinary GPU budget probes, about one second apart. Latch
    /// until a policy/scene change. The savings themselves would otherwise
    /// immediately switch the expensive pass back on.
    fn observe(&mut self, at_floor: bool, over_budget: bool) {
        if self.mode == Upscaling::Adaptive && !self.compositor() {
            self.floor_probes = if at_floor && over_budget { self.floor_probes + 1 } else { 0 };
        }
    }
}

pub struct Output {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    view: View,
    pub scene: Scene,
    /// Physical window size, independent of the current swapchain size.
    window: (u32, u32),
    software: bool,
    /// The swapchain is kept at the internal render size and the system
    /// compositor stretches it to the window. Always so with a software
    /// rasterizer; a host can also ask for it (see `OutputOptions`).
    upscaler: Upscaler,
    scale_factor: f32,
    /// Host limit independent of the adaptive GPU budget.
    scale_limit: f32,
    /// Extra downscale chosen by the GPU budget, 0.5..1.
    adapt: f32,
    last_probe: Instant,
    last_detail: Option<Instant>,
    probe_frame: u64,
    budget_probe: bool,
    /// Last measured GPU time for one frame, in milliseconds.
    pub gpu_ms: f32,
    pub frames: u64,
}

/// How a host wants its output presented.
#[derive(Clone, Copy, Debug, Default)]
pub struct OutputOptions {
    /// Present at the internal render size and let the system compositor
    /// stretch the image to the window. On a phone the screen has several
    /// times more pixels than the scene is drawn with, and the compositor
    /// scales for free, where our own upscale pass would cost more than the
    /// scene itself. Only valid where the platform scales swapchains (Android
    /// with Vulkan, DXGI).
    pub compositor_scales: bool,
    /// Wait for the display's refresh on every present. Hosts that pace
    /// themselves against the compositor (Windows) leave this off.
    pub vsync: bool,
}

impl Output {
    pub fn new(engine: &Engine, surface: wgpu::Surface<'static>, width: u32, height: u32, scale_factor: f32, p: &Params) -> Output {
        Output::with_options(engine, surface, width, height, scale_factor, p, OutputOptions::default())
    }

    pub fn with_options(
        engine: &Engine,
        surface: wgpu::Surface<'static>,
        width: u32,
        height: u32,
        scale_factor: f32,
        p: &Params,
        options: OutputOptions,
    ) -> Output {
        let caps = surface.get_capabilities(&engine.gpu.adapter);
        // The shaders write display-ready values, so a plain (non-sRGB) format
        // avoids a conversion; the renderer copes with either.
        let format = caps.formats.iter().copied().find(|f| !f.is_srgb()).or(caps.formats.first().copied()).unwrap_or(wgpu::TextureFormat::Bgra8Unorm);
        let mut config = surface
            .get_default_config(&engine.gpu.adapter, width.max(1), height.max(1))
            .expect("the surface is supported by the adapter it was created for");
        config.format = format;
        // Prefer Mailbox on hardware GPUs so the timer-paced, multi-monitor loop
        // never double-waits on VSync or serializes monitor 2 behind monitor 1.
        // On Windows DWM composites wallpaper windows tear-free at VBlank.
        config.present_mode = if !options.vsync && !engine.gpu.software && caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
            wgpu::PresentMode::Mailbox
        } else {
            wgpu::PresentMode::Fifo
        };
        config.desired_maximum_frame_latency = 1;
        config.alpha_mode = if caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque) { wgpu::CompositeAlphaMode::Opaque } else { caps.alpha_modes[0] };
        let compositor_scales = engine.gpu.software || options.compositor_scales;
        let adapt = if engine.gpu.software { 0.25 } else { 1.0 };
        // Defer allocation until the first visible frame. The host can set
        // its battery limit before we commit to a swapchain size.
        (config.width, config.height) = (0, 0);

        let mut scene = Scene::new(p);
        scene.set_size(width.max(1) as f32, height.max(1) as f32);
        Output {
            surface,
            config,
            view: engine.renderer.create_view(),
            scene,
            window: (width.max(1), height.max(1)),
            software: engine.gpu.software,
            upscaler: Upscaler::new(if compositor_scales { Upscaling::Compositor } else { Upscaling::Cubic }),
            scale_factor,
            scale_limit: 1.0,
            adapt,
            last_probe: Instant::now(),
            last_detail: None,
            probe_frame: 0,
            budget_probe: false,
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

    /// Change presentation at the next visible frame (e.g. AC power changed).
    pub fn set_presentation(&mut self, mode: Upscaling, scale_limit: f32) {
        let mode = if self.software { Upscaling::Compositor } else { mode };
        if mode != self.upscaler.mode {
            self.upscaler.mode = mode;
            self.reset_upscaling();
        }
        self.scale_limit = if self.software { 1.0 } else { scale_limit };
    }

    pub fn reset_upscaling(&mut self) {
        self.upscaler.floor_probes = 0;
        // A pending timestamp still belongs to the previous workload.
        self.budget_probe = false;
        self.gpu_ms = 0.0;
    }

    pub fn compositor_scales(&self) -> bool {
        self.upscaler.compositor()
    }

    pub fn adaptive_upscaling_active(&self) -> bool {
        self.upscaler.mode == Upscaling::Adaptive && self.compositor_scales()
    }

    pub fn resize(&mut self, _engine: &Engine, width: u32, height: u32, scale_factor: f32) {
        let (w, h) = (width.max(1), height.max(1));
        if (w, h) != self.window || self.scale_factor != scale_factor {
            self.reset_upscaling();
            self.scale_factor = scale_factor;
            self.window = (w, h);
            self.scene.set_size(w as f32, h as f32);
        }
    }

    pub fn presentation(&self) -> &wgpu::SurfaceConfiguration {
        &self.config
    }

    pub fn has_gpu_timer(&self) -> bool {
        self.view.has_gpu_timer()
    }

    /// Advance the scene by `dt` seconds and draw it. `fps` is the current
    /// target, used to judge how busy the GPU is.
    pub fn frame(&mut self, engine: &mut Engine, p: &Params, dt: f32, now: f64, fps: f32) -> Shown {
        self.frame_timed(engine, p, dt, now, fps, None)
    }

    /// Extra probes never force a wait or change the adaptation cadence.
    pub fn frame_timed(&mut self, engine: &mut Engine, p: &Params, dt: f32, now: f64, fps: f32, timing: Option<&mut FrameTimings>) -> Shown {
        let detailed = timing.is_some();
        let mut unused = FrameTimings::default();
        let timing = timing.unwrap_or(&mut unused);
        *timing = FrameTimings::default();
        let mut mark = detailed.then(Instant::now);
        let mut lap = || mark.as_mut().map_or(0, |previous| {
            let at = Instant::now();
            let elapsed = at.duration_since(*previous);
            *previous = at;
            elapsed.as_micros() as u64
        });
        let internal = internal_size(p, self.window.0, self.window.1, self.scale_factor, self.adapt * self.scale_limit);
        let size = if self.compositor_scales() { internal } else { self.window };
        if size != (self.config.width, self.config.height) {
            (self.config.width, self.config.height) = size;
            self.surface.configure(&engine.gpu.device, &self.config);
            timing.configure_us = lap();
        }

        let acquired = self.surface.get_current_texture();
        timing.acquire_us = lap();
        let texture = match acquired {
            wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => return Shown::Hidden,
            _ => {
                self.surface.configure(&engine.gpu.device, &self.config);
                timing.configure_us += lap();
                return Shown::Failed;
            }
        };
        self.scene.advance(dt, now, p);
        timing.simulate_us = lap();
        let target = texture.texture.create_view(&wgpu::TextureViewDescriptor::default());

        if let Some(sample) = engine.renderer.poll_gpu_times(&mut self.view) {
            if detailed && sample.passes_ns.is_some() {
                timing.gpu = Some((self.probe_frame, sample));
            }
            if self.budget_probe {
                let ms = sample.total_ns as f32 * 1e-6;
                self.gpu_ms = if self.gpu_ms > 0.0 { self.gpu_ms * 0.5 + ms * 0.5 } else { ms };
                self.last_probe = Instant::now();
                // Judge the raw sample at the sustained rate. A brief boost
                // or an expensive earlier resolution cannot trigger a switch.
                let at_floor = self.adapt <= MIN_SCALE && self.internal().0 < self.window.0 && self.internal().1 < self.window.1;
                self.upscaler.observe(at_floor, ms * fps.min(p.fps) / 10.0 > p.gpu_budget * 1.1);
                self.adjust(p, fps);
            }
        }

        let want_probe = self.last_probe.elapsed().as_secs_f32() >= 1.0;
        let extra = detailed && self.last_detail.is_none_or(|t| t.elapsed().as_millis() >= 200);
        let has_timer = self.view.has_gpu_timer();
        let start = (want_probe && !has_timer).then(Instant::now);
        self.view.set_detailed_timing(detailed);
        if engine.renderer.render_ex(&mut self.view, &self.scene.frame, p, internal, &target, self.config.format, (want_probe || extra) && has_timer) {
            self.probe_frame = self.frames + 1;
            self.budget_probe = want_probe;
            self.last_detail = detailed.then(Instant::now);
        }
        timing.submit_us = lap();
        if let Some(start) = start {
            let _ = engine.gpu.device.poll(wgpu::PollType::wait_indefinitely());
            self.gpu_ms = start.elapsed().as_secs_f32() * 1000.0;
            self.last_probe = Instant::now();
            self.adjust(p, fps);
            timing.fallback_wait_us = Some(lap());
        }
        engine.gpu.queue.present(texture);
        timing.present_us = lap();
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
        let (floor, budget) = if self.software { (SOFTWARE_MIN_SCALE, p.gpu_budget.max(SOFTWARE_BUDGET)) } else { (MIN_SCALE, p.gpu_budget) };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_sustained_gpu_pressure_at_the_floor_can_delegate_scaling() {
        for mode in [Upscaling::Cubic, Upscaling::Compositor, Upscaling::Adaptive] {
            let mut up = Upscaler::new(mode);
            for (floor, over) in [(false, true), (true, true), (true, false), (true, true)] {
                up.observe(floor, over);
                assert_eq!(up.compositor(), mode == Upscaling::Compositor);
            }
            up.observe(true, true);
            assert_eq!(up.compositor(), mode != Upscaling::Cubic);
            up.observe(false, false);
            assert_eq!(up.compositor(), mode != Upscaling::Cubic);
        }
    }

    #[test]
    fn stabilize_dt_smooths_jitter_and_tracks_lag() {
        // Steady 30 fps with +/- 3ms wakeup jitter locks to exact 1/30 s.
        let target30 = 1.0 / 30.0;
        assert!((stabilize_dt(0.0305, 30.0) - target30 as f32).abs() < 1e-6);
        assert!((stabilize_dt(0.0365, 30.0) - target30 as f32).abs() < 1e-6);
        // Steady 60 fps with +/- 2ms wakeup jitter locks to exact 1/60 s.
        let target60 = 1.0 / 60.0;
        assert!((stabilize_dt(0.0145, 60.0) - target60 as f32).abs() < 1e-6);
        assert!((stabilize_dt(0.0185, 60.0) - target60 as f32).abs() < 1e-6);
        // Genuine lag (missed frame) tracks real elapsed time, clamped at 0.1s.
        assert!((stabilize_dt(0.066, 30.0) - 0.066).abs() < 1e-6);
        assert!((stabilize_dt(0.5, 30.0) - 0.1).abs() < 1e-6);
    }
}
