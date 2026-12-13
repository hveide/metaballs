//! Local silent MP4s. Only a finalized bake can replace the selected clip.
//! A unique filename lets the currently playing video stay open on Windows.
#[cfg(not(windows))]
mod ffmpeg;
#[cfg(windows)]
mod mf;
mod motion;
#[cfg(windows)]
pub mod playback;
#[cfg(not(windows))]
use ffmpeg::Encoder;
#[cfg(windows)]
use mf::Encoder;

use crate::config::{self, Config};
use metaballs_core::{Params, PointerMode};
use metaballs_render::{Gpu, Renderer};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quality {
    #[default]
    High,
    Balanced,
    Small,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Options {
    pub quality: Quality,
    pub seconds: u32,
    pub fps: u32,
    pub parallax: f32,
}

impl Default for Options {
    fn default() -> Self {
        Self { quality: Quality::High, seconds: 0, fps: 60, parallax: 0.0 }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub enabled: bool,
    pub options: Options,
    pub clip: Option<Clip>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Clip {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub options: Options,
    #[serde(default)]
    pub bake_ms: u64,
    #[serde(default)]
    pub bytes: u64,
}

pub fn dir() -> PathBuf {
    #[cfg(windows)]
    if std::env::var_os("METABALLS_HOME").is_none() {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(local).join("Metaballs").join("Videos");
        }
    }
    config::dir().join("Videos")
}

pub fn suggested_seconds(p: &Params) -> u32 {
    // At default drift rate the slowest waves take about a minute. Scale
    // duration, never simulation speed. Round up to a convenient 15 s step.
    let rate = if p.sim == metaballs_core::SimKind::Drift { p.drift_rate / 0.12 } else { 1.0 };
    ((4.0 / (p.speed * p.speed_mul * rate).max(0.1) - 0.0001).ceil() as u32).clamp(4, 40) * 15
}

impl Clip {
    pub fn path(&self) -> PathBuf {
        dir().join(format!("loop-{}.mp4", self.id))
    }
    pub fn frames(&self) -> u32 {
        self.options.seconds.saturating_mul(self.options.fps)
    }
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    pub fn valid(&self) -> bool {
        (2..=600).contains(&self.options.seconds)
            && (10..=60).contains(&self.options.fps)
            && (0.0..=1.0).contains(&self.options.parallax)
            && [self.width, self.height].iter().all(|v| (64..=3840).contains(v) && v % 2 == 0)
            && self.width * self.height <= 3840 * 2160
    }
    pub fn new(mut options: Options, screen: [u32; 2], p: &Params) -> Self {
        // Zero in the editor means Auto. A saved clip always has a concrete
        // duration, independent of subsequent changes to the live scene.
        if options.seconds == 0 {
            options.seconds = suggested_seconds(p);
        }
        let [w, h] = screen.map(|v| v.max(1) as f64);
        let max_side = match options.quality {
            Quality::High => 3840.0,
            Quality::Balanced => 1920.0,
            Quality::Small => 1280.0,
        };
        let k = (max_side / w.max(h)).min((3840.0 * 2160.0 / (w * h)).sqrt()).min(1.0);
        let even = |v: f64| ((v * k / 2.0).floor() as u32 * 2).max(64);
        let id = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
        Self { id, width: even(w), height: even(h), options, bake_ms: 0, bytes: 0 }
    }
    pub fn bitrate(&self) -> u32 {
        let bpp = match self.options.quality {
            Quality::High => 0.28,
            Quality::Balanced => 0.16,
            Quality::Small => 0.10,
        };
        (self.width as f64 * self.height as f64 * self.options.fps as f64 * bpp).clamp(800_000.0, 50_000_000.0) as u32
    }
    /// Prefer the last comparable encode on this PC. Duration changes the
    /// number of frames but does not change the codec's target bits/second.
    pub fn estimate(&self, previous: Option<Clip>) -> Estimate {
        if let Some(old) = previous.filter(|c| {
            c.valid()
                && c.size() == self.size()
                && c.options.quality == self.options.quality
                && c.options.fps == self.options.fps
                && c.bytes > 0
                && c.bake_ms > 0
        }) {
            let bps = old.bytes as f64 * 8.0 / old.options.seconds as f64;
            let seconds = old.bake_ms as f64 * 0.001 * self.frames() as f64 / old.frames() as f64;
            return Estimate::new(bps, self.options.seconds, seconds, true);
        }

        // Mercury, 30 fps. Full bakes on the Linux reference machine, not
        // samples drawn in the settings window. See docs/video.md.
        let (pixels, frames, elapsed, bytes, seconds) = match self.options.quality {
            Quality::High if self.options.fps > 30 => (2560 * 1600, 1800, 30.286, 16287700, 30),
            Quality::High => (2560 * 1600, 900, 13.906, 14294068, 30),
            Quality::Balanced => (1920 * 1200, 11250, 119.642, 49682669, 375),
            Quality::Small => (1280 * 800, 11250, 60.845, 15113925, 375),
        };
        let ratio = self.width as f64 * self.height as f64 / pixels as f64;
        let time = elapsed * self.frames() as f64 / frames as f64 * ratio;
        // The Windows sink uses a target bitrate. FFmpeg uses constant
        // quality, so extrapolate its measured average bits per pixel.
        let bps = if cfg!(windows) {
            self.bitrate() as f64
        } else {
            bytes as f64 * 8.0 / seconds as f64 * ratio * self.options.fps as f64 / (frames / seconds) as f64
        };
        Estimate::new(bps, self.options.seconds, time, false)
    }

    fn parameters(&self, source: &Params) -> Params {
        let mut p = source.clone();
        p.adaptive = false;
        p.res_scale = 1.0;
        (p.steps, p.field_scale) = match self.options.quality {
            Quality::High => (64.0, 1.0),
            Quality::Balanced => (48.0, 0.75),
            Quality::Small => (32.0, 0.5),
        };
        p.pointer_mode = PointerMode::None;
        p.pointer_blob = 0.0;
        p.tap_burst = 0.0;
        p.light_follow = 0.0;
        p.tilt = 0.0;
        p
    }
}

pub struct Estimate {
    pub mbps: f64,
    pub mb: f64,
    pub seconds: f64,
    pub previous: bool,
}

impl Estimate {
    fn new(bps: f64, length: u32, seconds: f64, previous: bool) -> Self {
        Self { mbps: bps / 1e6, mb: bps * length as f64 / 8e6, seconds, previous }
    }
}

#[derive(Default)]
pub struct Progress {
    pub frames: AtomicU32,
    pub cancel: AtomicBool,
}

fn io(e: std::io::Error) -> String {
    e.to_string()
}

struct PartialFile(PathBuf);
impl Drop for PartialFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub fn bake(mut clip: Clip, source: &Params, low_power: bool, progress: &Progress) -> Result<Clip, String> {
    let start = std::time::Instant::now();
    if !clip.valid() {
        return Err("Use 2–600 s, 10–60 fps and a video size up to 4K.".into());
    }
    let path = clip.path();
    std::fs::create_dir_all(dir()).map_err(io)?;
    let temp = PartialFile(path.with_extension("partial.mp4"));
    let p = clip.parameters(source);
    let gpu = pollster::block_on(Gpu::new(Gpu::instance(), None, low_power))?;
    let mut renderer = Renderer::new(&gpu.device, &gpu.queue);
    let mut view = renderer.create_view();
    let mut encoder = Encoder::new(&temp.0, clip)?;
    let mut poster = None;
    let cancelled = || progress.cancel.load(Ordering::Relaxed);
    motion::generate(
        &p,
        &clip,
        |frame| {
            let pixels = renderer.snapshot(&mut view, frame, &p, clip.size(), clip.size());
            if poster.is_none() {
                poster = thumbnail(clip, &pixels);
            }
            encoder.write(&pixels)?;
            progress.frames.fetch_add(1, Ordering::Relaxed);
            Ok(())
        },
        cancelled,
    )?;
    encoder.finish()?;
    if cancelled() {
        return Err("Bake cancelled.".into());
    }
    clip.bytes = std::fs::metadata(&temp.0).map_err(io)?.len();
    if clip.bytes < 256 {
        return Err("Encoder produced an empty file.".into());
    }
    std::fs::rename(&temp.0, &path).map_err(io)?;
    if let Some(png) = poster {
        let _ = std::fs::write(path.with_extension("png"), png);
    }
    clip.bake_ms = start.elapsed().as_millis() as u64;
    Ok(clip)
}

// Keep a modest still so Settings can show the actual bake without
// launching a second decoder or simulating the wallpaper continuously.
fn thumbnail(clip: Clip, pixels: &[u8]) -> Option<Vec<u8>> {
    let step = clip.width.max(clip.height).div_ceil(1024);
    let mut preview = Vec::new();
    for row in pixels.chunks_exact(clip.width as usize * 4).step_by(step as usize) {
        for px in row.as_chunks::<4>().0.iter().step_by(step as usize) {
            preview.extend_from_slice(px);
        }
    }
    let mut data = Vec::new();
    let mut output = png::Encoder::new(&mut data, clip.width.div_ceil(step), clip.height.div_ceil(step));
    output.set_color(png::ColorType::Rgba);
    output.set_depth(png::BitDepth::Eight);
    output.write_header().ok()?.write_image_data(&preview).ok()?;
    Some(data)
}

pub fn command(args: &[String]) -> Result<(), String> {
    let mut cfg = Config::load();
    let mut opt = cfg.app.video.options;
    let mut display = display_size();
    let mut play = false;
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let mut value = || it.next().ok_or_else(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--seconds" => {
                opt.seconds = match value()?.as_str() {
                    "auto" => 0,
                    v => v.parse().map_err(|_| "bad duration")?,
                }
            }
            "--fps" => opt.fps = value()?.parse().map_err(|_| "bad fps")?,
            "--size" => {
                let (w, h) = value()?.split_once('x').ok_or("use WIDTHxHEIGHT")?;
                display = [w.parse().map_err(|_| "bad width")?, h.parse().map_err(|_| "bad height")?];
            }
            "--quality" => {
                opt.quality = match value()?.as_str() {
                    "high" => Quality::High,
                    "balanced" => Quality::Balanced,
                    "small" => Quality::Small,
                    _ => return Err("Use high, balanced or small.".into()),
                }
            }
            "--parallax" => opt.parallax = 0.35,
            "--no-parallax" => opt.parallax = 0.0,
            "--play" => play = true,
            "--set" | "--look" | "--preset" => {
                config::apply_option(&mut cfg.state, flag, value()?)?;
            }
            _ => return Err(format!("unknown option {flag}")),
        }
    }
    let clip = Clip::new(opt, display, &cfg.state.params);
    let clip = bake(clip, &cfg.state.params, cfg.app.low_power_gpu, &Progress::default())?;
    if play {
        let mut saved = Config::load();
        saved.app.video = Settings { enabled: true, options: opt, clip: Some(clip) };
        saved.save().map_err(io)?;
    }
    println!("{}", clip.path().display());
    Ok(())
}

pub fn display_size() -> [u32; 2] {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::HiDpi::*;
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let prev = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let size = [GetSystemMetrics(SM_CXSCREEN) as u32, GetSystemMetrics(SM_CYSCREEN) as u32];
        SetThreadDpiAwarenessContext(prev);
        size
    }
    #[cfg(not(windows))]
    {
        [1920, 1080]
    }
}

// Limited-range BT.709. Average chroma across a 2×2 block to avoid coloured
// fringes on moving silhouettes. Write straight into the encoder's buffer.
#[cfg(any(windows, test))]
fn nv12(src: &[u8], dst: &mut [u8], width: usize) {
    let (luma, uv) = dst.split_at_mut(src.len() / 4);
    for (px, y) in src.as_chunks::<4>().0.iter().zip(luma) {
        *y = (16 + ((47 * px[0] as i32 + 157 * px[1] as i32 + 16 * px[2] as i32 + 128) >> 8)) as u8;
    }
    for (pair, chroma) in src.chunks_exact(width * 8).zip(uv.chunks_exact_mut(width)) {
        let (top, bottom) = pair.split_at(width * 4);
        for ((a, b), out) in top.as_chunks::<8>().0.iter().zip(bottom.as_chunks::<8>().0).zip(chroma.as_chunks_mut::<2>().0) {
            let sum = |i: usize| i32::from(a[i]) + i32::from(a[i + 4]) + i32::from(b[i]) + i32::from(b[i + 4]);
            let (r, g, b) = (sum(0), sum(1), sum(2));
            out[0] = (128 + ((-26 * r - 86 * g + 112 * b + 512) >> 10)) as u8;
            out[1] = (128 + ((112 * r - 102 * g - 10 * b + 512) >> 10)) as u8;
        }
    }
}

// Crop to fill instead of distorting the geometry on mixed-aspect monitors.
#[cfg(any(windows, test))]
fn crop((cw, ch): (u32, u32), (w, h): (u32, u32)) -> (u32, u32, u32, u32) {
    let scale = (cw as f64 / w as f64).min(ch as f64 / h as f64);
    let width = ((w as f64 * scale).round() as u32).clamp(1, cw);
    let height = ((h as f64 * scale).round() as u32).clamp(1, ch);
    ((cw - width) / 2, (ch - height) / 2, width, height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use metaballs_core::State;

    #[test]
    fn slow_auto_bakes_preserve_the_look_and_ignore_adaptive_quality() {
        let mut state = State::fresh();
        state.apply_look("mercury");
        state.apply_preset("power", "saver");
        state.params.speed_mul = 0.2;
        state.params.zoom = 1.7;
        let p = &state.params;
        let clip = Clip::new(Options::default(), [2560, 1600], p);
        assert!(clip.valid());
        assert_eq!(clip.size(), (2560, 1600));
        assert_eq!(clip.options.seconds, 375);
        assert_eq!(clip.frames(), 22500);
        let baked = clip.parameters(p);
        assert_eq!(baked.speed_mul, 0.2);
        assert_eq!(baked.zoom, 1.7);
        assert!(!baked.interaction_enabled() && !baked.adaptive);
        assert_eq!((baked.res_scale, baked.steps, baked.field_scale), (1.0, 64.0, 1.0));
        assert!(p.adaptive && p.interaction_enabled());
        state.params.speed_mul = 0.0;
        assert_eq!(suggested_seconds(&state.params), 600);
    }

    #[test]
    fn estimates_use_bitrate_times_duration_and_comparable_history() {
        let mut c = Clip::new(Options { seconds: 30, ..Default::default() }, [1920, 1080], &State::fresh().params);
        let before = c.estimate(None);
        assert!((before.mb - before.mbps * 30.0 / 8.0).abs() < 0.0001);
        let mut previous = c;
        previous.bytes = 15_000_000;
        previous.bake_ms = 13000;
        c.options.seconds = 180;
        let after = c.estimate(Some(previous));
        assert!(after.previous);
        assert_eq!(after.mb, 90.0);
        assert_eq!(after.seconds, 78.0);
        assert!((c.estimate(None).mb - before.mb * 6.0).abs() < 0.001);
        c.options.fps = 24;
        assert!(!c.estimate(Some(previous)).previous);
        assert_eq!(c.bitrate(), (1920.0_f64 * 1080.0 * 24.0 * 0.28) as u32);
    }

    #[test]
    fn even_dimensions_and_centered_crops() {
        let p = State::fresh().params;
        for size in [[3840, 2160], [6400, 4800], [1235, 1945], [1600, 2560], [1280, 720]] {
            let c = Clip::new(Options::default(), size, &p);
            assert!(c.valid());
            assert!(c.width <= size[0] && c.height <= size[1]);
            assert!((c.width as f64 / c.height as f64 - size[0] as f64 / size[1] as f64).abs() < 0.003);
        }
        assert_eq!(crop((2560, 1600), (1920, 1080)), (0, 80, 2560, 1440));
        assert_eq!(crop((2560, 1600), (1080, 1920)), (830, 0, 900, 1600));
    }

    #[test]
    fn neutral_nv12_has_legal_range_and_shared_chroma() {
        let mut yuv = [0; 6];
        nv12(&[255; 16], &mut yuv, 2);
        assert_eq!(yuv, [235, 235, 235, 235, 128, 128]);
        nv12(&[0; 16], &mut yuv, 2);
        assert_eq!(yuv, [16, 16, 16, 16, 128, 128]);
        nv12(&[255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255], &mut yuv, 2);
        assert_eq!(yuv, [63, 172, 32, 235, 128, 128]);
    }

    #[test]
    fn old_configs_default_to_live_and_clips_round_trip() {
        let mut cfg = Config::from_json(r#"{"app":{"paused":true,"windowsUpscaleOnAc":true}}"#).unwrap();
        assert_eq!(cfg.app.video, Settings::default());
        assert!(cfg.app.paused && cfg.app.windows_upscale_on_ac);
        cfg.app.video.clip = Some(Clip::new(Options::default(), [1920, 1080], &cfg.state.params));
        cfg.app.video.enabled = true;
        assert_eq!(Config::from_json(&cfg.to_json()), Some(cfg));
    }
}
