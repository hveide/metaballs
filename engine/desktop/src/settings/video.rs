//! Settings owns the offline job. Playback is owned by the wallpaper, so
//! closing Settings after a bake leaves the video running.
use super::{egui, App, Duration, Instant};
use crate::video::{self, Clip, Progress, Quality};
use std::sync::{atomic::Ordering, Arc};

struct Job {
    handle: std::thread::JoinHandle<Result<Clip, String>>,
    progress: Arc<Progress>,
    clip: Clip,
    start: Instant,
}

#[derive(Default)]
pub(super) struct Panel {
    job: Option<Job>,
    message: Option<String>,
    poster: Option<(u64, Option<egui::TextureHandle>)>,
}

fn duration(s: u32) -> String {
    if s >= 60 {
        format!("{} min {:02} s", s / 60, s % 60)
    } else {
        format!("{s} s")
    }
}

fn poster(ctx: &egui::Context, clip: Clip) -> Option<egui::TextureHandle> {
    let path = clip.path().with_extension("png");
    let file = std::fs::File::open(path).ok()?;
    let mut reader = png::Decoder::new(std::io::BufReader::new(file)).read_info().ok()?;
    let (w, h) = reader.info().size();
    if w > 1024 || h > 1024 || reader.info().color_type != png::ColorType::Rgba || reader.info().bit_depth != png::BitDepth::Eight {
        return None;
    }
    let mut data = vec![0; reader.output_buffer_size()?];
    reader.next_frame(&mut data).ok()?;
    Some(ctx.load_texture(
        "Baked frame",
        egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &data),
        egui::TextureOptions::LINEAR,
    ))
}

impl Panel {
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn cancel(&mut self) {
        if let Some(job) = self.job.take() {
            job.progress.cancel.store(true, Ordering::Relaxed);
            let _ = job.handle.join();
        }
    }

    pub fn still(&mut self, ui: &mut egui::Ui, rect: egui::Rect, clip: Clip) {
        if self.poster.as_ref().map(|p| p.0) != Some(clip.id) {
            self.poster = Some((clip.id, poster(ui.ctx(), clip)));
        }
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, egui::Color32::from_gray(18));
        if let Some((_, Some(tex))) = &self.poster {
            let size = tex.size_vec2();
            let scale = (rect.width() / size.x).max(rect.height() / size.y);
            let area = egui::Rect::from_center_size(rect.center(), size * scale);
            let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
            painter.image(tex.id(), area, uv, egui::Color32::WHITE);
        }
        let caption = egui::Rect::from_min_size(rect.left_bottom() + egui::vec2(16.0, -48.0), egui::vec2(156.0, 30.0));
        painter.rect_filled(caption, 6.0, egui::Color32::from_black_alpha(170));
        painter.text(
            caption.center(),
            egui::Align2::CENTER_CENTER,
            "Video  ·  Still preview",
            egui::FontId::proportional(14.0),
            egui::Color32::WHITE,
        );
        ui.allocate_rect(rect, egui::Sense::hover());
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }
}

impl App {
    pub(super) fn poll_bake(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.video.job else { return };
        if !job.handle.is_finished() {
            ctx.request_repaint_after(Duration::from_millis(200));
            return;
        }
        let job = self.video.job.take().unwrap();
        let result = job.handle.join().unwrap_or_else(|_| Err("The encoder stopped unexpectedly.".to_owned()));
        self.video.message = Some(match result {
            Err(e) => e,
            Ok(clip) => {
                // Preserve tray toggles made while the background job ran.
                if self.dirty.is_none() {
                    if let Some(cfg) = self.watcher.poll() {
                        self.cfg = cfg;
                    }
                }
                self.cfg.app.video.clip = Some(clip);
                self.cfg.app.video.enabled = cfg!(windows);
                self.dirty = Some(Instant::now());
                match self.flush_settings() {
                    Ok(()) => format!("Saved {} frames in {:.1} s.", clip.frames(), job.start.elapsed().as_secs_f32()),
                    Err(e) => format!("Video saved, but settings could not be updated. {e}"),
                }
            }
        });
    }

    fn begin_bake(&mut self, clip: Clip, ctx: &egui::Context) -> Result<(), String> {
        self.cfg.save().map_err(|e| e.to_string())?;
        self.dirty = None;
        self.watcher.poll();
        let p = self.cfg.state.params.clone();
        let low = self.cfg.app.low_power_gpu;
        let progress = Arc::new(Progress::default());
        let signal = progress.clone();
        let ctx = ctx.clone();
        let start = Instant::now();
        let handle = std::thread::Builder::new()
            .name("video-bake".into())
            .spawn(move || {
                let result = video::bake(clip, &p, low, &signal);
                ctx.request_repaint();
                result
            })
            .map_err(|e| e.to_string())?;
        self.video.job = Some(Job { handle, progress, clip, start });
        self.video.message = None;
        Ok(())
    }

    pub(super) fn video_tab(&mut self, ui: &mut egui::Ui) {
        let busy = self.video.busy();
        let settings = &mut self.cfg.app.video;
        let saved = settings.clip.filter(|c| c.valid() && c.path().is_file());
        ui.horizontal(|ui| {
            ui.strong("Wallpaper");
            ui.add_enabled_ui(!busy, |ui| {
                ui.selectable_value(&mut settings.enabled, false, "Live");
                ui.add_enabled_ui(saved.is_some() && cfg!(windows), |ui| {
                    ui.selectable_value(&mut settings.enabled, true, "Video");
                });
            });
        });
        if settings.enabled {
            ui.label("The video follows its baked camera path. Switch to Live for pointer interaction.");
            if let Some(e) = self.live.as_ref().and_then(|l| l.video_error.as_ref()) {
                ui.colored_label(ui.visuals().error_fg_color, format!("{e} Using Live until you select Video again."));
            }
        } else {
            ui.label("Bake the current look into a silent loop. Video playback skips simulation and pointer input.");
        }
        if let Some(c) = saved {
            let mb = c.path().metadata().map_or(0.0, |m| m.len() as f64 / 1e6);
            ui.weak(format!("Saved  ·  {}×{}  ·  {} fps  ·  {}  ·  {mb:.1} MB", c.width, c.height, c.options.fps, duration(c.options.seconds)));
            ui.horizontal_wrapped(|ui| {
                if ui.button("Open videos folder").clicked() {
                    #[cfg(windows)]
                    crate::win::open_folder(&video::dir());
                    #[cfg(not(windows))]
                    let _ = std::process::Command::new("xdg-open").arg(video::dir()).spawn();
                }
                if ui.button("Copy MP4 path").clicked() {
                    ui.ctx().copy_text(c.path().display().to_string())
                }
            });
        } else if settings.clip.is_some() {
            ui.weak("The saved MP4 is missing. Bake a new loop.");
        }
        ui.separator();
        ui.strong("Bake a new loop");
        let o = &mut settings.options;
        let p = &self.cfg.state.params;
        let suggested = video::suggested_seconds(p);
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("Quality");
                for (quality, label) in [(Quality::High, "High"), (Quality::Balanced, "Balanced"), (Quality::Small, "Small")] {
                    ui.selectable_value(&mut o.quality, quality, label);
                }
            });
            ui.weak(match o.quality {
                Quality::High => "Native up to 4K. Full-resolution field and 64 march steps.",
                Quality::Balanced => "Up to 1920 px on the long side and 48 march steps.",
                Quality::Small => "Up to 1280 px on the long side and 32 march steps.",
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Frame rate");
                for rate in [15, 20, 24, 30, 60] {
                    ui.selectable_value(&mut o.fps, rate, format!("{rate}"));
                }
                ui.weak("fps");
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Length");
                if ui.selectable_label(o.seconds == 0, format!("Auto · {}", duration(suggested))).clicked() {
                    o.seconds = 0;
                }
                if ui.selectable_label(o.seconds != 0, "Custom").clicked() && o.seconds == 0 {
                    o.seconds = suggested;
                }
            });
            if o.seconds > 0 {
                ui.add(egui::Slider::new(&mut o.seconds, 5..=600).suffix(" s"));
            } else {
                ui.weak("Auto gives slower motion a longer loop, up to 10 minutes.");
            }
            let mut parallax = o.parallax > 0.0;
            if ui.checkbox(&mut parallax, "Bake parallax").changed() {
                o.parallax = if parallax {
                    if p.parallax > 0.0 {
                        p.parallax
                    } else {
                        0.35
                    }
                } else {
                    0.0
                };
            }
            if parallax {
                ui.add(egui::Slider::new(&mut o.parallax, 0.01..=1.0).text("Camera travel"));
            }
        });
        ui.separator();
        if let Some(job) = &self.video.job {
            let done = job.progress.frames.load(Ordering::Relaxed);
            let total = job.clip.frames();
            let elapsed = job.start.elapsed().as_secs_f32();
            ui.add(egui::ProgressBar::new(done as f32 / total as f32).show_percentage());
            let status = if done == total {
                "Finishing MP4…".into()
            } else if done < 8 {
                "Preparing frames…".into()
            } else {
                format!("About {} left", duration((elapsed * (total - done) as f32 / done as f32).ceil() as u32))
            };
            ui.label(format!("{done} / {total} frames   ·   {status}"));
            ui.weak("You can minimize Settings while the video bakes.");
            if ui.button("Cancel bake").clicked() {
                job.progress.cancel.store(true, Ordering::Relaxed);
            }
            return;
        }
        let clip = Clip::new(*o, video::display_size(), p);
        let estimate = clip.estimate(saved);
        let source = if estimate.previous {
            "Previous bake"
        } else if cfg!(windows) {
            "Encoder target"
        } else {
            "Linux reference"
        };
        ui.label(format!("{}×{}  ·  {} frames  ·  {}", clip.width, clip.height, clip.frames(), duration(clip.options.seconds)));
        ui.label(format!("≈ {:.1} MB  ·  {:.2} Mbps  ·  {source}", estimate.mb, estimate.mbps)).on_hover_text(
            "Estimated file size is the bitrate times the loop length divided by eight. Actual compression varies with motion and detail.",
        );
        let machine = if estimate.previous { "the last similar bake on this PC" } else { "Mercury on Linux with an RX 9070" };
        ui.weak(format!("About {} to bake, based on {machine}. The estimate updates during baking.", duration(estimate.seconds.ceil() as u32)));
        let recording = self.running && self.live.as_ref().is_some_and(|l| l.profile.active);
        let label = if cfg!(windows) { "Bake and use video" } else { "Bake MP4" };
        if ui.add_enabled(!recording && clip.valid(), egui::Button::new(label).min_size(egui::vec2(160.0, 32.0))).clicked() {
            if let Err(e) = self.begin_bake(clip, ui.ctx()) {
                self.video.message = Some(e);
            }
        }
        if recording {
            ui.weak("Finish the performance recording before baking.");
        }
        if let Some(msg) = &self.video.message {
            ui.label(msg);
        }
        #[cfg(windows)]
        if !self.running {
            ui.horizontal(|ui| {
                ui.label("Wallpaper is stopped.");
                self.start_button(ui);
            });
        }
    }
}
