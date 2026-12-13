//! The saved configuration: the look (parameters and selected presets) plus
//! the settings that only make sense for the installed app.
//!
//! The settings window writes this file; the wallpaper process watches it and
//! applies changes live. A file is the whole protocol: it survives either
//! process restarting and needs no socket.

use metaballs_core::State;
use metaballs_render::output::Upscaling;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::SystemTime;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AppSettings {
    /// Stop rendering while one or more windows hide the desktop.
    pub pause_when_covered: bool,
    /// Stop rendering while the system's battery saver is on.
    pub pause_on_battery_saver: bool,
    /// Stop rendering whenever the computer runs on battery.
    pub pause_on_battery: bool,
    /// Draw on the main monitor only.
    pub primary_only: bool,
    /// Ask for the integrated GPU on machines with two.
    pub low_power_gpu: bool,
    /// When the battery cap is on, also reduce idle cadence and presentation cost.
    pub battery_economy: bool,
    /// Hand off scaling on AC as well, without changing resolution or cadence.
    pub windows_upscale_on_ac: bool,
    /// Let adaptive resolution drop the cubic pass on a saturated iGPU.
    pub adaptive_upscale_on_ac: bool,
    pub video: crate::video::Settings,
    /// Rendering stopped by the user.
    pub paused: bool,
}

impl AppSettings {
    // Preserve the explicit Windows switch from earlier configuration files.
    pub fn ac_upscaling(&self) -> Upscaling {
        if self.windows_upscale_on_ac {
            Upscaling::Compositor
        } else if self.adaptive_upscale_on_ac {
            Upscaling::Adaptive
        } else {
            Upscaling::Cubic
        }
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        AppSettings {
            pause_when_covered: true,
            pause_on_battery_saver: true,
            pause_on_battery: false,
            primary_only: false,
            low_power_gpu: true,
            battery_economy: true,
            windows_upscale_on_ac: false,
            adaptive_upscale_on_ac: true,
            video: Default::default(),
            paused: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Config {
    pub state: State,
    pub app: AppSettings,
}

/// Folder for the config file and log: `%APPDATA%\Metaballs` on Windows,
/// `$XDG_CONFIG_HOME/metaballs` (or `~/.config/metaballs`) elsewhere.
/// `METABALLS_HOME` overrides it, for tests.
pub fn dir() -> PathBuf {
    if let Some(d) = std::env::var_os("METABALLS_HOME") {
        return PathBuf::from(d);
    }
    if cfg!(windows) {
        if let Some(d) = std::env::var_os("APPDATA") {
            return PathBuf::from(d).join("Metaballs");
        }
    }
    if let Some(d) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(d).join("metaballs");
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).unwrap_or_default();
    PathBuf::from(home).join(".config").join("metaballs")
}

pub fn path() -> PathBuf {
    dir().join("config.json")
}

impl Config {
    pub fn from_json(text: &str) -> Option<Config> {
        let v: serde_json::Value = serde_json::from_str(text).ok()?;
        let app = v.get("app").and_then(|a| serde_json::from_value(a.clone()).ok()).unwrap_or_default();
        Some(Config { state: State::from_json(&v), app })
    }

    pub fn to_json(&self) -> String {
        // Serialized straight from the structs, so f32 values print as "0.8"
        // and not as their f64 expansion.
        #[derive(Serialize)]
        struct Saved<'a> {
            params: &'a metaballs_core::Params,
            sel: &'a std::collections::BTreeMap<String, String>,
            app: &'a AppSettings,
        }
        serde_json::to_string_pretty(&Saved { params: &self.state.params, sel: &self.state.sel, app: &self.app }).unwrap_or_default()
    }

    /// The saved config, or the defaults if there is none or it is unreadable.
    pub fn load() -> Config {
        std::fs::read_to_string(path()).ok().and_then(|t| Config::from_json(&t)).unwrap_or_default()
    }

    /// Write atomically, so the wallpaper never reads a half-written file.
    pub fn save(&self) -> std::io::Result<()> {
        let dir = dir();
        std::fs::create_dir_all(&dir)?;
        let tmp = dir.join("config.json.tmp");
        std::fs::write(&tmp, self.to_json())?;
        std::fs::rename(&tmp, path())
    }
}

/// Apply one look option from the command line: `--look id`, `--preset
/// category=id` or `--set key=value`. Returns Ok(false) if `flag` is not one
/// of those.
pub fn apply_option(state: &mut State, flag: &str, value: &str) -> Result<bool, String> {
    match flag {
        "--look" => {
            if !state.apply_look(value) {
                return Err(format!("unknown look {value}"));
            }
        }
        "--preset" => {
            let (cat, id) = value.split_once('=').ok_or("--preset takes category=id")?;
            if !state.apply_preset(cat, id) {
                return Err(format!("unknown preset {value}"));
            }
        }
        "--set" => {
            let (key, val) = value.split_once('=').ok_or("--set takes key=value")?;
            let json = serde_json::from_str(val).unwrap_or(serde_json::Value::String(val.to_string()));
            if !state.set(key, json) {
                return Err(format!("cannot set {value}"));
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// `metaballs set ...`: change the saved settings from the command line. The
/// running wallpaper picks the change up like any other.
pub fn set_command(args: &[String]) -> Result<(), String> {
    let mut cfg = Config::load();
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        match flag.as_str() {
            "--live" => cfg.app.video.enabled = false,
            "--video" => {
                if cfg.app.video.clip.is_none() { return Err("Bake a video first.".into()); }
                cfg.app.video.enabled = true;
            }
            "--pause" => cfg.app.paused = true,
            "--resume" => cfg.app.paused = false,
            "--reset" => cfg = Config::default(),
            _ => {
                let value = it.next().ok_or(format!("{flag} needs a value"))?;
                if !apply_option(&mut cfg.state, flag, value)? {
                    return Err(format!("unknown option {flag}"));
                }
            }
        }
    }
    cfg.save().map_err(|e| format!("could not save settings: {e}"))
}

/// Notices when the config file changes, by its modification time. Checking
/// costs one `stat`, so the wallpaper does it a few times a second.
pub struct Watcher {
    seen: Option<SystemTime>,
}

impl Watcher {
    pub fn new() -> Watcher {
        Watcher { seen: modified() }
    }

    /// The new config, if the file changed since the last call.
    pub fn poll(&mut self) -> Option<Config> {
        let now = modified();
        if now == self.seen {
            return None;
        }
        self.seen = now;
        std::fs::read_to_string(path()).ok().and_then(|t| Config::from_json(&t))
    }
}

fn modified() -> Option<SystemTime> {
    std::fs::metadata(path()).and_then(|m| m.modified()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_tolerance() {
        let mut c = Config::default();
        c.state.apply_look("mercury");
        c.app.paused = true;
        c.app.windows_upscale_on_ac = true;
        assert_eq!(Config::from_json(&c.to_json()).unwrap(), c);
        // Missing sections and unknown keys fall back to defaults instead of failing.
        let partial = Config::from_json(r#"{"params":{"blend":0.9,"notAKey":1},"app":{"paused":true,"future":3}}"#).unwrap();
        assert_eq!(partial.state.params.blend, 0.9);
        assert_eq!(partial.app.ac_upscaling(), Upscaling::Adaptive);
        let forced = Config::from_json(r#"{"app":{"windowsUpscaleOnAc":true}}"#).unwrap();
        assert_eq!(forced.app.ac_upscaling(), Upscaling::Compositor);
        c.app.windows_upscale_on_ac = false;
        c.app.adaptive_upscale_on_ac = false;
        assert_eq!(Config::from_json(&c.to_json()).unwrap().app.ac_upscaling(), Upscaling::Cubic);
        assert!(partial.app.paused && partial.app.pause_when_covered && partial.app.battery_economy);
        assert!(Config::from_json("not json").is_none());
    }
}
