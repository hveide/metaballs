//! The settings window: a live preview next to tabs of presets and sliders.
//! Every change is written to the config file, which the wallpaper process
//! picks up within half a second.

mod video;

use crate::config::{self, AppSettings, Config};
use crate::profile;
use crate::runner::PowerPlan;
use eframe::egui;
use metaballs_core::params::{Control, ControlKind};
use metaballs_core::{presets, EngineKind, Scene};
use metaballs_render::{internal_size, Renderer, View};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub const TITLE: &str = "Metaballs Settings";
const LABEL_WIDTH: f32 = 150.0;
/// egui samples textures as display-ready values, which is what the renderer writes.
const PREVIEW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Tabs for everyday use; the lab's categories follow on a second row.
const MAIN_TABS: [(&str, &str); 6] = [("looks", "Looks"), ("general", "General"), ("camera", "Camera"), ("video","Video"), ("performance", "Performance"), ("app", "Wallpaper")];
/// Samples kept for the graphs on the Performance tab (one a second).
const HISTORY: usize = 90;

pub fn run() -> Result<(), String> {
    #[cfg(windows)]
    if !crate::win::claim_settings_window() {
        return Ok(());
    }
    let icon = egui::IconData { rgba: include_bytes!("../assets/icon-64.rgba").to_vec(), width: 64, height: 64 };
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_icon(std::sync::Arc::new(icon))
            .with_inner_size([1180.0, 720.0])
            .with_min_inner_size([820.0, 520.0]),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    // Opening the settings window must not wake the discrete GPU by default.
    if Config::load().app.low_power_gpu {
        if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
            setup.power_preference = wgpu::PowerPreference::LowPower;
        }
    }
    eframe::run_native(TITLE, options, Box::new(|cc| Ok(Box::new(App::new(cc)?)))).map_err(|e| e.to_string())
}

struct Preview {
    w: u32,
    h: u32,
    view: wgpu::TextureView,
    id: egui::TextureId,
}

/// What the wallpaper process reports in `status.json`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Live {
    pid: u32,
    layout: String,
    profile: profile::Status,
    version: String,
    state: String,
    fps: f32,
    actual_fps: f32,
    sample_seconds: f64,
    cpu_percent: f32,
    mem_mb: f32,
    uptime: f64,
    gpu: String,
    software: bool,
    on_battery: bool,
    battery_percent: Option<u8>,
    draw_watts: Option<f32>,
    screens: Vec<LiveScreen>,
    video: Option<VideoStatus>,
    video_error: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct VideoStatus {
    path: String,
    loops: u64,
    waits: u64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct LiveScreen {
    size: [u32; 2],
    internal: [u32; 2],
    /// Extra downscale chosen to stay inside the GPU budget.
    scale: f32,
    dpi_scale: f32,
    compositor_scales: bool,
    adaptive_upscaling_active: bool,
    gpu_ms: f32,
    covered: bool,
}

impl Live {
    /// Percent of each second the GPU spends on the wallpaper.
    fn gpu_load(&self) -> f32 {
        if self.state != "running" {
            return 0.0;
        }
        self.screens.iter().filter(|s| !s.covered).map(|s| s.gpu_ms * self.fps / 10.0).sum()
    }
}

struct App {
    video: video::Panel,
    cfg: Config,
    /// When the config last changed and has not been written yet.
    dirty: Option<Instant>,
    watcher: config::Watcher,
    tab: String,
    renderer: Renderer,
    view: View,
    scene: Scene,
    preview: Option<Preview>,
    /// No GPU: the preview then renders smaller and slower, like the wallpaper.
    software: bool,
    start: Instant,
    last_frame: f64,
    next_preview: f64,
    on_battery: bool,
    was_down: bool,
    /// Wallpaper process state, refreshed once a second.
    running: bool,
    #[cfg_attr(not(windows), allow(dead_code))]
    autostart: bool,
    live: Option<Live>,
    /// GPU load and CPU use over the last minute and a half, in percent.
    history: VecDeque<[f32; 2]>,
    last_status: f64,
    duration: u32,
    profile_request: Option<(bool, f64)>,
    profile_error: Option<String>,
    /// "Copied" confirmation: which button, and until when.
    copied: Option<(&'static str, f64)>,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Result<App, Box<dyn std::error::Error + Send + Sync>> {
        let rs = cc.wgpu_render_state.as_ref().ok_or("no GPU renderer available")?;
        let renderer = Renderer::new(&rs.device, &rs.queue);
        let view = renderer.create_view();
        let cfg = Config::load();
        let scene = Scene::new(&cfg.state.params);
        let initial_tab = if cfg.app.video.enabled { "video" } else { "looks" };
        cc.egui_ctx.global_style_mut(|s| {
            s.spacing.item_spacing = egui::vec2(8.0, 6.0);
            s.spacing.slider_width = 130.0;
        });
        Ok(App {
            video: video::Panel::default(),
            cfg,
            dirty: None,
            watcher: config::Watcher::new(),
            // METABALLS_TAB opens a given tab, for screenshots in tests.
            tab: std::env::var("METABALLS_TAB").unwrap_or(initial_tab.into()),
            renderer,
            view,
            scene,
            preview: None,
            software: rs.adapter.get_info().device_type == wgpu::DeviceType::Cpu,
            start: Instant::now(),
            last_frame: 0.0,
            next_preview: 0.0,
            on_battery: false,
            was_down: false,
            running: false,
            autostart: false,
            live: None,
            history: VecDeque::new(),
            last_status: -10.0,
            duration: 120,
            profile_request: None,
            profile_error: None,
            copied: None,
        })
    }

    fn refresh_status(&mut self, now: f64) {
        if now - self.last_status < if self.profile_request.is_some() { 0.2 } else { 1.0 } {
            return;
        }
        self.last_status = now;
        let path = config::dir().join("status.json");
        #[cfg(windows)]
        {
            self.running = crate::win::wallpaper_running();
            self.autostart = crate::win::autostart_enabled();
            self.on_battery = crate::win::on_battery();
        }
        #[cfg(not(windows))]
        {
            // No wallpaper host here; a recent status file stands in, for testing this window.
            self.running = std::fs::metadata(&path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age.as_secs() < 30);
        }
        let live: Option<Live> = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok());
        if let Some(l) = &live {
            #[cfg(windows)]
            if !self.running && l.layout == "Window" {
                self.running = crate::win::has_profile_host(l.pid);
            }
            if self.live.as_ref().is_none_or(|old| old.uptime != l.uptime) && self.running && l.sample_seconds >= 0.25 {
                self.history.push_back([l.gpu_load(), l.cpu_percent]);
                while self.history.len() > HISTORY {
                    self.history.pop_front();
                }
            }
        }
        if let Some((active, requested)) = self.profile_request {
            if live.as_ref().is_some_and(|l| l.profile.active == active || l.profile.error.is_some()) {
                self.profile_request = None;
            } else if now - requested > 5.0 {
                self.profile_request = None;
                self.profile_error = Some("The wallpaper did not confirm the request. Check that it is running the same version.".into());
            }
        }
        self.live = live;
        // Pick up changes made elsewhere, such as Pause in the tray menu.
        if self.dirty.is_none() {
            if let Some(new) = self.watcher.poll() {
                self.cfg = new;
            }
        }
    }

    // ------------------------------------------------------------ preview

    fn preview(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame, now: f64) {
        let rect = ui.available_rect_before_wrap();
        // The preview is a second renderer. Don't let it compete with the
        // wallpaper while measuring it, even when changing tabs.
        let baking = self.video.busy();
        if baking || self.running && self.live.as_ref().is_some_and(|l| l.profile.active) {
            ui.allocate_rect(rect, egui::Sense::hover());
            if let Some(preview) = &self.preview {
                let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
                ui.painter().image(preview.id, rect, uv, egui::Color32::WHITE);
            }
            ui.painter().rect_filled(rect, 0.0, egui::Color32::from_black_alpha(138));
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, if baking { "Baking video…" } else { "Preview paused during recording" }, egui::FontId::proportional(17.0), egui::Color32::WHITE);
            ui.ctx().request_repaint_after(Duration::from_millis(if self.profile_request.is_some() { 200 } else { 1000 }));
            return;
        }
        if self.cfg.app.video.enabled && self.live.as_ref().is_none_or(|l| l.video_error.is_none())
            && matches!(self.tab.as_str(), "video" | "performance" | "app") {
            if let Some(clip) = self.cfg.app.video.clip.filter(|c| c.valid()) {
                self.video.still(ui, rect, clip);
                return;
            }
        }
        let p = &self.cfg.state.params;
        let interactive = p.interaction_enabled() && !self.cfg.app.video.enabled;
        let response = ui.allocate_rect(rect, if interactive { egui::Sense::click_and_drag() } else { egui::Sense::hover() });
        let Some(rs) = frame.wgpu_render_state() else { return };
        let ppp = ui.ctx().pixels_per_point();
        let w = ((rect.width() * ppp).round() as u32).max(16);
        let h = ((rect.height() * ppp).round() as u32).max(16);

        if self.preview.as_ref().is_none_or(|p| p.w != w || p.h != h) {
            let texture = rs.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("preview"),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: PREVIEW_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let mut egui_renderer = rs.renderer.write();
            let id = match self.preview.take() {
                Some(old) => {
                    egui_renderer.update_egui_texture_from_wgpu_texture(&rs.device, &view, wgpu::FilterMode::Linear, old.id);
                    old.id
                }
                None => egui_renderer.register_native_texture(&rs.device, &view, wgpu::FilterMode::Linear),
            };
            self.next_preview = now;
            self.preview = Some(Preview { w, h, view, id });
            self.scene.set_size(w as f32, h as f32);
        }

        // Pointer, in the same -1..1 coordinates the wallpaper uses.
        let pointer = &mut self.scene.pointer;
        let idle = if interactive {
            let down = response.is_pointer_button_down_on();
            match response.hover_pos().or(response.interact_pointer_pos()) {
                Some(pos) => {
                    let nx = (pos.x - rect.left()) / rect.width() * 2.0 - 1.0;
                    let ny = 1.0 - (pos.y - rect.top()) / rect.height() * 2.0;
                    if down && !self.was_down {
                        pointer.press(nx, ny, now);
                    } else {
                        pointer.moved(nx, ny, now);
                    }
                }
                None => pointer.leave(),
            }
            if !down && self.was_down {
                pointer.release(now, false);
            }
            self.was_down = down;
            if pointer.down { 0.0 } else { pointer.idle(now) }
        } else {
            pointer.clear();
            self.was_down = false;
            f64::MAX
        };
        let plan = PowerPlan::new(p, self.on_battery, self.cfg.app.battery_economy);
        let fps = plan.fps(p, idle, self.software);
        let preview = self.preview.as_ref().expect("created above");
        // UI input (including moving the cursor over the controls) can cause
        // repaints at monitor refresh rate. Reuse the last texture in between.
        if now >= self.next_preview {
            let dt = crate::runner::stabilize_dt(now - self.last_frame, fps);
            self.last_frame = now;
            let interval = 1.0 / f64::from(fps);
            self.next_preview = if now - self.next_preview >= interval { now + interval } else { self.next_preview + interval };
            self.scene.advance(dt, now, p);
            let scale = if self.software { 0.4 } else { plan.scale(p, (w, h), ppp) };
            let internal = internal_size(p, w, h, ppp, scale);
            self.renderer.render(&mut self.view, &self.scene.frame, p, internal, &preview.view, PREVIEW_FORMAT);
        }
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        ui.painter().image(preview.id, rect, uv, egui::Color32::WHITE);

        ui.ctx().request_repaint_after(Duration::from_secs_f64((self.next_preview - now).max(0.0)));
    }

    // ------------------------------------------------------------ controls

    fn tabs(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.spacing_mut().button_padding.x = 3.0;
            for (id, label) in MAIN_TABS {
                ui.selectable_value(&mut self.tab, id.to_string(), label);
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.weak("Fine-tune");
            for cat in presets().categories.iter().filter(|c| !c.app_only) {
                ui.selectable_value(&mut self.tab, cat.id.clone(), cat.label.as_str());
            }
        });
    }

    fn looks(&mut self, ui: &mut egui::Ui) {
        let current = self.cfg.state.sel.get("look").cloned();
        let width = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
        egui::Grid::new("looks").num_columns(2).show(ui, |ui| {
            for (i, look) in presets().looks.iter().enumerate() {
                let selected = current.as_deref() == Some(look.id.as_str());
                let button = egui::Button::new(look.name.as_str()).selected(selected);
                if ui.add_sized([width, 30.0], button).clicked() {
                    self.cfg.state.apply_look(&look.id);
                }
                if i % 2 == 1 {
                    ui.end_row();
                }
            }
        });
        ui.add_space(4.0);
        ui.weak("A look sets everything except General, Camera and Power.");
    }

    fn category(&mut self, ui: &mut egui::Ui, id: &str) {
        let Some(cat) = presets().category(id) else { return };
        if id == "interact" {
            ui.weak("None also turns off pointer parallax and the interaction frame-rate boost.");
        }
        let current = self.cfg.state.sel.get(id).cloned();
        if !cat.presets.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for preset in &cat.presets {
                    let selected = current.as_deref() == Some(preset.id.as_str());
                    let mut response = ui.add(egui::Button::new(preset.name.as_str()).selected(selected));
                    if !preset.note.is_empty() {
                        response = response.on_hover_text(preset.note.as_str());
                    }
                    if response.clicked() {
                        self.cfg.state.apply_preset(id, &preset.id);
                    }
                }
            });
            ui.separator();
        }
        for control in &cat.controls {
            if !control.visible(&self.cfg.state.params) {
                continue;
            }
            ui.horizontal(|ui| {
                // A fixed label column keeps the widgets aligned and inside the panel.
                ui.allocate_ui_with_layout(egui::vec2(LABEL_WIDTH, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_min_width(LABEL_WIDTH);
                    ui.add(egui::Label::new(control.label.as_str()).truncate());
                });
                self.control(ui, control);
            });
        }
        if cat.app_only {
            ui.add_space(4.0);
            let defaults = &presets().defaults;
            let changed = cat.controls.iter().any(|c| self.cfg.state.params.get(&c.key) != defaults.get(&c.key));
            if ui.add_enabled(changed, egui::Button::new("Reset these")).clicked() {
                for c in &cat.controls {
                    if let Some(v) = defaults.get(&c.key) {
                        self.cfg.state.set(&c.key, v);
                    }
                }
            }
        }
    }

    fn control(&mut self, ui: &mut egui::Ui, c: &Control) {
        let state = &mut self.cfg.state;
        let Some(value) = state.params.get(&c.key) else { return };
        match c.kind {
            ControlKind::Range => {
                // Values are stored as f32; round to a short decimal so the slider's
                // own snapping is not mistaken for a change, and the file stays readable.
                let clean = |x: f64| (x * 1e4).round() / 1e4;
                let was = clean(value.as_f64().unwrap_or(0.0));
                let mut v = was;
                let step = if c.step > 0.0 { c.step as f64 } else { 0.01 };
                ui.add(egui::Slider::new(&mut v, c.min as f64..=c.max as f64).step_by(step));
                if (clean(v) - was).abs() > 1e-6 {
                    state.set(&c.key, json!(clean(v)));
                }
            }
            ControlKind::Select => {
                ui.horizontal(|ui| {
                    for option in &c.options {
                        let text = match option {
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        };
                        let selected = match (option, &value) {
                            (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
                            (a, b) => a == b,
                        };
                        if ui.selectable_label(selected, text).clicked() && !selected {
                            state.set(&c.key, option.clone());
                        }
                    }
                });
            }
            ControlKind::Toggle => {
                let mut on = value.as_bool().unwrap_or(false);
                if ui.checkbox(&mut on, "").changed() {
                    state.set(&c.key, json!(on));
                }
            }
            ControlKind::Color => {
                let mut rgb = parse_hex(value.as_str().unwrap_or("#000000"));
                if ui.color_edit_button_srgb(&mut rgb).changed() {
                    state.set(&c.key, json!(format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])));
                }
            }
        }
    }

    // ------------------------------------------------------------ performance

    fn start_button(&mut self, ui: &mut egui::Ui) {
        #[cfg(windows)]
        if ui.button("Start").clicked() {
            crate::win::start_wallpaper();
            self.last_status = -10.0;
        }
        #[cfg(not(windows))]
        let _ = ui;
    }

    fn flush_settings(&mut self) -> std::io::Result<()> {
        if self.dirty.is_some() {
            self.cfg.save()?;
            self.watcher.poll();
            self.dirty = None;
        }
        Ok(())
    }

    fn profile_controls(&mut self, ui: &mut egui::Ui, live: &Live) {
        let rec = &live.profile;
        let mut command = None;
        ui.horizontal(|ui| {
            let label = if self.profile_request.is_some() { "Waiting…" } else if rec.active { "Stop and save" } else { "Record profile" };
            let button = egui::Button::new(label).min_size(egui::vec2(115.0, 27.0));
            if ui.add_enabled(self.profile_request.is_none() && !self.video.busy(), button).clicked() {
                command = Some(if rec.active { 0 } else { self.duration });
            }
            if rec.active {
                let remaining = (f64::from(rec.duration) - rec.elapsed).ceil().max(0.0) as u32;
                let color = if ui.visuals().dark_mode { egui::Color32::from_rgb(255, 158, 85) } else { egui::Color32::from_rgb(161, 67, 12) };
                ui.colored_label(color, format!("Recording   {}:{:02} left", remaining / 60, remaining % 60));
                if ui.button("Minimize").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                }
            } else {
                for (seconds, label) in profile::DURATIONS.into_iter().zip(["30 s", "2 min", "5 min"]) {
                    ui.selectable_value(&mut self.duration, seconds, label);
                }
            }
        });
        if let Some(seconds) = command {
            // Publish any edit still inside the slider debounce window
            // before asking the other process to open or close the log.
            if let Err(e) = self.flush_settings() {
                self.profile_error = Some(format!("Could not save the latest settings. {e}"));
                if seconds != 0 {
                    ui.colored_label(ui.visuals().error_fg_color, self.profile_error.as_deref().unwrap());
                    return;
                }
            } else {
                self.profile_error = None;
            }
            #[cfg(windows)]
            let sent = crate::win::request_profile(live.pid, seconds);
            #[cfg(not(windows))]
            let sent = false;
            if sent {
                self.profile_request = Some((seconds != 0, self.start.elapsed().as_secs_f64()));
                self.last_status = -10.0;
            } else {
                self.profile_error = Some("Could not reach the Windows wallpaper process.".into());
            }
        }
        if let Some(err) = self.profile_error.as_ref().or(rec.error.as_ref()) {
            ui.colored_label(ui.visuals().error_fg_color, err);
        }
        if rec.active {
            let frac = (rec.elapsed / f64::from(rec.duration.max(1))).clamp(0.0, 1.0);
            ui.add(egui::ProgressBar::new(frac as f32).desired_height(4.0));
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("{} frames  ·  {} GPU samples  ·  {} late", rec.frames, rec.probes, rec.late));
                if let Some(p95) = rec.p95_ms {
                    ui.label(format!("p95 {p95:.1} ms")).on_hover_text("95th percentile of frame intervals in the last sample");
                }
            });
            ui.weak("Minimize Settings to expose the desktop. Recording continues if you close this window.");
        } else if !rec.file.is_empty() {
            ui.label(format!("{}  ·  {:.0} s  ·  {} frames", if rec.error.is_some() { "Partial log" } else { "Saved" }, rec.elapsed, rec.frames));
            ui.label(&rec.file);
            let folder = config::dir().join(profile::DIRECTORY);
            ui.horizontal(|ui| {
                #[cfg(windows)]
                if ui.button("Open log folder").clicked() {
                    crate::win::open_folder(&folder);
                }
                self.copy_button(ui, "profile", "Copy file path", || folder.join(&rec.file).display().to_string());
            });
        } else {
            ui.weak("Saves frame timings, hardware, power and settings to a local JSONL file. Nothing is uploaded.");
        }
        ui.separator();
    }

    fn performance(&mut self, ui: &mut egui::Ui) {
        let Some(live) = self.live.clone().filter(|_| self.running) else {
            ui.horizontal(|ui| {
                ui.label("The wallpaper is not running.");
                self.start_button(ui);
            });
            return;
        };
        self.profile_controls(ui, &live);
        let p = self.cfg.state.params.clone();
        let load = live.gpu_load();
        let screen = live.screens.iter().find(|s| !s.covered).or(live.screens.first()).cloned().unwrap_or_default();
        let pixels = |s: [u32; 2]| (s[0] as f32 * s[1] as f32).max(1.0);

        // Fixed column widths, so a long value wraps instead of widening the panel.
        let value_width = (ui.available_width() - 140.0).max(120.0);
        egui::Grid::new("live").num_columns(2).spacing([12.0, 6.0]).min_col_width(128.0).max_col_width(value_width).show(ui, |ui| {
            let row = |ui: &mut egui::Ui, name: &str, value: String| {
                ui.weak(name);
                ui.label(value);
                ui.end_row();
            };
            row(ui, "State", if live.software && live.video.is_none() { format!("{}, software rendering", live.state) } else { live.state.clone() });
            row(ui, "Frame rate", format!("{:.0} of {:.0} fps", live.actual_fps, live.fps));
            let more = if live.screens.len() > 1 { format!(", {} screens", live.screens.len()) } else { String::new() };
            row(
                ui,
                "Resolution",
                format!(
                    "{}×{} of {}×{} ({:.0}% of the pixels{more})",
                    screen.internal[0],
                    screen.internal[1],
                    screen.size[0],
                    screen.size[1],
                    100.0 * pixels(screen.internal) / pixels(screen.size)
                ),
            );
            if screen.scale < 0.995 && screen.internal[0] != 0 {
                row(ui, "Auto scale", format!("lowered to {:.0}% to stay in budget", screen.scale * 100.0));
            }
            if live.video.is_none() && screen.internal != screen.size && screen.internal[0] != 0 {
                let filter = if screen.adaptive_upscaling_active {
                    "Windows (auto)"
                } else if screen.compositor_scales {
                    "Windows compositor"
                } else {
                    "Cubic filter"
                };
                row(ui, "Upscaling", filter.into());
            }
            if let Some(v) = &live.video {
                row(ui, "Playback", v.path.clone());
                row(ui, "Video", format!("{} loops, {} decoder waits",v.loops,v.waits));
            } else {
                row(ui, "GPU time per frame", format!("{:.2} ms", screen.gpu_ms));
                if live.software {
                    row(ui, "Rendering load", format!("{load:.0}% of one core's time"));
                } else {
                    row(ui, "GPU load", format!("{load:.1}% (budget {:.0}%)", p.gpu_budget));
                }
            }
            row(ui, "CPU", format!("{:.1}% of one core", live.cpu_percent));
            row(ui, "Memory", format!("{:.0} MB", live.mem_mb));
            let power = match (live.on_battery, live.battery_percent, live.draw_watts) {
                (true, Some(pct), Some(w)) => format!("on battery, {pct}%, whole computer {w:.1} W"),
                (true, Some(pct), None) => format!("on battery, {pct}%"),
                (true, None, _) => "on battery".to_string(),
                (false, _, _) => "plugged in".to_string(),
            };
            row(ui, "Power", power);
            row(ui, "GPU", live.gpu.clone());
        });

        ui.add_space(6.0);
        if live.video.is_some() {
            ui.weak("Video decoding and presentation run outside the live renderer. Its GPU timestamp estimates are unavailable.");
            return;
        }
        if let Some(e) = &live.video_error {
            ui.colored_label(ui.visuals().error_fg_color,format!("{e} Using Live."));
        }
        let top = self.history.iter().fold(1.0f32, |m, v| m.max(v[0]).max(v[1]));
        // A round scale a little above the highest sample.
        let max = [2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 400.0].into_iter().find(|m| *m >= top * 1.1).unwrap_or(800.0);
        let gpu_color = egui::Color32::from_rgb(255, 150, 60);
        let cpu_color = egui::Color32::from_rgb(110, 170, 255);
        ui.horizontal(|ui| {
            ui.weak(format!("Last {} s, scale 0 to {max:.0}%", HISTORY));
            ui.colored_label(gpu_color, "GPU load");
            ui.colored_label(cpu_color, "CPU");
        });
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 64.0), egui::Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 4.0, ui.visuals().extreme_bg_color);
        for (channel, color) in [(1, cpu_color), (0, gpu_color)] {
            let points: Vec<egui::Pos2> = self
                .history
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let x = rect.right() - 4.0 - (self.history.len() - 1 - i) as f32 * (rect.width() - 8.0) / (HISTORY - 1) as f32;
                    egui::pos2(x, rect.bottom() - 4.0 - (v[channel] / max).clamp(0.0, 1.0) * (rect.height() - 8.0))
                })
                .collect();
            if points.len() > 1 {
                painter.add(egui::Shape::line(points, egui::Stroke::new(1.5, color)));
            }
        }

        ui.add_space(8.0);
        ui.separator();
        if live.software {
            ui.label("No graphics card is in use");
            ui.weak("This computer or session has no usable GPU, so the picture is drawn by the processor at 10 frames a second and a low resolution. The Power presets have little effect here.");
            return;
        }
        if screen.internal.contains(&0) || screen.gpu_ms <= 0.0 {
            ui.weak("Power estimates appear after the first timed frame.");
            return;
        }
        ui.label("Estimated GPU load by Power preset");
        ui.add_space(2.0);
        let Some(power) = presets().category("power") else { return };
        let selected = self.cfg.state.sel.get("power").cloned();
        let screens = live.screens.iter().filter(|s| !s.covered).count().max(1) as f32;
        let mut choice = None;
        egui::Grid::new("estimates").num_columns(4).spacing([14.0, 6.0]).show(ui, |ui| {
            for preset in &power.presets {
                let mut q = p.clone();
                q.patch(&preset.p);
                let plan = PowerPlan::new(&q, live.on_battery, self.cfg.app.battery_economy);
                let scale = plan.scale(&q, (screen.size[0], screen.size[1]), screen.dpi_scale);
                let (w, h) = internal_size(&q, screen.size[0].max(1), screen.size[1].max(1), screen.dpi_scale.max(0.5), scale);
                let mut ms = screen.gpu_ms * (w as f32 * h as f32) / pixels(screen.internal);
                if q.effective_engine() == EngineKind::Raymarch && p.steps > 0.0 {
                    // More march steps only matter near silhouettes; count half of the change.
                    ms *= 1.0 + 0.5 * (q.steps / p.steps - 1.0);
                }
                let fps = plan.fps(&q, f64::MAX, false);
                let is_selected = selected.as_deref() == Some(preset.id.as_str());
                if ui.add(egui::Button::new(preset.name.as_str()).selected(is_selected).min_size(egui::vec2(84.0, 0.0))).clicked() {
                    choice = Some(preset.id.clone());
                }
                ui.label(format!("{fps:.0} fps"));
                ui.label(format!("{w}×{h}"));
                let load = ms * fps / 10.0 * screens;
                if q.adaptive && load > q.gpu_budget {
                    // Over budget, the resolution drops (to half at most) until it fits.
                    ui.label(format!("≈ {:.1}%, lower resolution", (load * 0.25).max(q.gpu_budget)));
                } else {
                    ui.label(format!("≈ {load:.1}%"));
                }
                ui.end_row();
            }
        });
        if let Some(id) = choice {
            self.cfg.state.apply_preset("power", &id);
        }
        ui.add_space(4.0);
        if live.on_battery && p.auto_saver {
            ui.weak(if self.cfg.app.battery_economy {
                "On battery, up to 20 fps during interaction and 15 fps after 8 seconds of inactivity. Estimates use the idle rate."
            } else {
                "On battery the frame rate is capped at 20."
            });
        }
        ui.weak("Scaled from the frame time measured now, by pixel count and frame rate. Slab is the cheapest renderer, Raymarch the costliest.");
    }

    // ------------------------------------------------------------ wallpaper tab

    fn copy_button(&mut self, ui: &mut egui::Ui, id: &'static str, label: &str, text: impl FnOnce() -> String) -> egui::Response {
        let now = self.start.elapsed().as_secs_f64();
        let done = self.copied.is_some_and(|(which, until)| which == id && now < until);
        let response = ui.button(if done { "Copied" } else { label });
        if response.clicked() {
            ui.ctx().copy_text(text());
            self.copied = Some((id, now + 2.0));
        }
        response
    }

    fn app_tab(&mut self, ui: &mut egui::Ui) {
        if cfg!(windows) {
            ui.horizontal(|ui| {
                ui.label(if self.running { "The wallpaper is running." } else { "The wallpaper is not running." });
                #[cfg(windows)]
                if self.running {
                    if ui.button("Stop").clicked() {
                        crate::win::stop_wallpaper();
                        self.last_status = -10.0;
                    }
                } else {
                    self.start_button(ui);
                }
            });
            #[cfg(windows)]
            {
                let mut auto = self.autostart;
                if ui.checkbox(&mut auto, "Start with Windows").changed() && crate::win::set_autostart(auto) {
                    self.autostart = auto;
                }
            }
            ui.separator();
        } else {
            ui.weak("The wallpaper host for this platform is not built yet. The preview and settings work.");
            ui.separator();
        }
        let auto_saver = self.cfg.state.params.auto_saver;
        let a: &mut AppSettings = &mut self.cfg.app;
        ui.checkbox(&mut a.paused, "Pause");
        ui.checkbox(&mut a.pause_when_covered, "Pause when windows cover the desktop");
        ui.checkbox(&mut a.pause_on_battery, "Pause on battery");
        ui.checkbox(&mut a.pause_on_battery_saver, "Pause in battery saver");
        ui.add_enabled(auto_saver, egui::Checkbox::new(&mut a.battery_economy, "Extra savings on battery"))
            .on_hover_text("With the Power tab's battery cap on, use 15 fps when idle, limit adaptive resolution and let Windows scale the image on Direct3D.");
        if cfg!(windows) {
            use metaballs_render::output::Upscaling::*;
            let mut mode = a.ac_upscaling();
            ui.horizontal_wrapped(|ui| {
                ui.label("Plugged-in upscaling");
                ui.selectable_value(&mut mode, Adaptive, "Auto")
                    .on_hover_text("On integrated Direct3D 12 GPUs, switch to Windows if adaptive resolution reaches its minimum and still exceeds the GPU budget.");
                ui.selectable_value(&mut mode, Cubic, "Cubic").on_hover_text("Always keep the app's smooth cubic filter.");
                ui.selectable_value(&mut mode, Compositor, "Windows")
                    .on_hover_text("Skip the full-screen upscale pass on Direct3D 12. Edges may look different.");
            });
            if mode != a.ac_upscaling() {
                a.windows_upscale_on_ac = mode == Compositor;
                a.adaptive_upscale_on_ac = mode == Adaptive;
            }
        }
        ui.checkbox(&mut a.primary_only, "Main screen only");
        ui.checkbox(&mut a.low_power_gpu, "Use the low-power GPU").on_hover_text("On laptops with two GPUs, the built-in one uses less battery");
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("Restart simulation").clicked() {
                self.scene.restart();
            }
            if ui.button("Reset all settings").clicked() {
                self.cfg = Config::default();
            }
        });
        ui.separator();
        ui.label(format!("Version {}", crate::VERSION));
        ui.weak("To update, paste this into PowerShell:");
        ui.horizontal(|ui| {
            ui.add(egui::Label::new(egui::RichText::new(crate::INSTALL_COMMAND).monospace().small()).truncate());
        });
        ui.horizontal(|ui| {
            self.copy_button(ui, "command", "Copy command", || crate::INSTALL_COMMAND.to_string());
            self.copy_button(ui, "diagnostics", "Copy diagnostics", diagnostics).on_hover_text("Version, status and logs, for reporting a problem");
            #[cfg(windows)]
            if ui.button("Open settings folder").clicked() {
                crate::win::open_folder(&config::dir());
            }
        });
    }
}

fn parse_hex(s: &str) -> [u8; 3] {
    let s = s.trim_start_matches('#');
    let byte = |i: usize| s.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok()).unwrap_or(0);
    [byte(0), byte(2), byte(4)]
}

/// Everything worth sending along with a problem report.
fn diagnostics() -> String {
    let dir = config::dir();
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_else(|_| "(none)".into());
    let tail = |name: &str| {
        let text = read(name);
        let lines: Vec<&str> = text.lines().collect();
        lines[lines.len().saturating_sub(40)..].join("\n")
    };
    let cfg = Config::load();
    format!(
        "Metaballs {} on {}\n\nstatus:\n{}\n\nmetaballs.log:\n{}\n\nmetaballs.log.1 (previous run):\n{}\n\nsettings.log:\n{}\n\nsettings: {:?}\nselected: {:?}\n",
        crate::VERSION,
        std::env::consts::OS,
        read("status.json"),
        tail("metaballs.log"),
        tail("metaballs.log.1"),
        tail("settings.log"),
        cfg.app,
        cfg.state.sel,
    )
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll_bake(ctx);
    }

    fn on_exit(&mut self) {
        self.video.cancel();
        let _ = self.flush_settings();
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // Minimized windows need no preview or status polling. Finish
        // debounced writes first, including changes just before minimizing.
        if self.dirty.is_none() && ui.input(|i| i.viewport().minimized == Some(true)) {
            return;
        }
        let now = self.start.elapsed().as_secs_f64();
        self.refresh_status(now);
        let before = self.cfg.clone();

        egui::Panel::right("controls").resizable(false).exact_size(440.0).show(ui, |ui| {
            ui.add_space(4.0);
            self.tabs(ui);
            ui.separator();
            if self.tab != "video" && (self.cfg.app.video.enabled || self.video.busy()) {
                ui.horizontal_wrapped(|ui| {
                    let msg = if self.video.busy() { "Baking video…" } else { "Video mode · Bake again to apply edits." };
                    ui.weak(msg);
                    if ui.button("Video").clicked() { self.tab = "video".into(); }
                });
            }
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                let tab = self.tab.clone();
                match tab.as_str() {
                    "looks" => self.looks(ui),
                    "video" => self.video_tab(ui),
                    "performance" => self.performance(ui),
                    "app" => self.app_tab(ui),
                    id => self.category(ui, id),
                }
            });
        });
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| self.preview(ui, frame, now));

        if self.cfg != before {
            self.dirty = Some(Instant::now());
        }
        // Write shortly after the last change, not on every step of a slider drag.
        if self.dirty.is_some_and(|t| t.elapsed() > Duration::from_millis(150)) {
            if let Err(e) = self.flush_settings() {
                crate::info!("could not save settings: {e}");
                self.dirty = Some(Instant::now());
            }
        }
    }
}
