//! Shared host code lives in `metaballs_render::output`; this module adds the
//! desktop power policy and log file.

use metaballs_core::Params;
pub use metaballs_render::output::stabilize_dt;
#[cfg(windows)]
pub use metaballs_render::output::{Engine, Output, Shown};

/// Keep battery limits out of saved presets. They disappear immediately on AC.
#[derive(Clone, Copy)]
pub struct PowerPlan {
    battery: bool,
    pub economy: bool,
}

impl PowerPlan {
    pub fn new(p: &Params, battery: bool, extra_savings: bool) -> Self {
        Self { battery, economy: battery && p.auto_saver && extra_savings }
    }

    pub fn fps(self, p: &Params, idle: f64, software: bool) -> f32 {
        let fps = metaballs_render::output::target_fps(p, idle, self.battery, software);
        if self.economy && idle >= 8.0 { fps.min(15.0) } else { fps }
    }

    /// A separate opt-in on AC keeps the cubic filter for existing installs.
    pub fn use_compositor(self, can_stretch: bool, on_ac: bool) -> bool {
        can_stretch && (self.economy || (!self.battery && on_ac))
    }

    /// Cap the pixel count *before* applying the preset's render scale.
    /// Balanced at 16:9 tops out at 800x450, even on a 4K panel. Never
    /// increase an existing DPI reduction or override a fixed-resolution look.
    pub fn scale(self, p: &Params, size: (u32, u32), dpr: f32) -> f32 {
        if !self.economy || !p.adaptive {
            return 1.0;
        }
        let dpr = dpr.max(0.5);
        let pixels = size.0.max(1) as f32 * size.1.max(1) as f32;
        ((1600.0 * 900.0 / pixels).sqrt() * dpr / dpr.min(p.max_dpr)).min(1.0)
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

#[cfg(test)]
mod tests {
    use super::*;
    use metaballs_render::internal_size;

    #[test]
    fn battery_is_reversible_and_respects_cadence_options() {
        let mut p = metaballs_core::State::fresh().params;
        let fps = |p: &Params, battery, extra, idle, cpu| PowerPlan::new(p, battery, extra).fps(p, idle, cpu);
        assert_eq!(fps(&p, true, true, 0.1, false), 20.0);
        assert_eq!(fps(&p, true, true, 8.0, false), 15.0);
        assert_eq!(fps(&p, true, false, 9.0, false), 20.0);
        assert_eq!(fps(&p, true, true, 9.0, true), 10.0);
        assert_eq!(fps(&p, false, true, 9.0, false), 30.0);
        p.auto_saver = false;
        assert_eq!(fps(&p, true, true, 9.0, false), 30.0);
        assert!(!PowerPlan::new(&p, true, true).economy);
    }

    #[test]
    fn scaling_opt_in_only_affects_supported_ac_outputs() {
        let p = metaballs_core::State::fresh().params;
        let ac = PowerPlan::new(&p, false, true);
        assert!(!ac.use_compositor(true, false));
        assert!(ac.use_compositor(true, true));
        assert!(!ac.use_compositor(false, true));
        assert_eq!(ac.fps(&p, 60.0, false), p.fps);
        assert!(PowerPlan::new(&p, true, true).use_compositor(true, false));
        assert!(!PowerPlan::new(&p, true, false).use_compositor(true, true));
    }

    #[test]
    fn battery_pixel_limit_composes_with_dpi_and_power_presets() {
        let mut p = metaballs_core::State::fresh().params;
        let plan = PowerPlan::new(&p, true, true);
        let size = |p: &Params, w, h, dpi| internal_size(p, w, h, dpi, plan.scale(p, (w, h), dpi));
        assert_eq!(size(&p, 1920, 1080, 1.25), (800, 450));
        assert_eq!(size(&p, 2160, 3840, 2.0), (450, 800));
        assert_eq!(size(&p, 1280, 720, 1.0), (640, 360));
        assert_eq!(size(&p, 1920, 1080, 2.0), (720, 405));
        p.adaptive = false;
        assert_eq!(size(&p, 1920, 1080, 1.0), (960, 540));
        assert_eq!(PowerPlan::new(&p, false, true).scale(&p, (3840, 2160), 1.0), 1.0);
    }
}
