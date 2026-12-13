//! Metaballs live wallpaper.
//!
//!   metaballs                 run as the desktop wallpaper
//!   metaballs settings        open the settings window
//!   metaballs open            start the wallpaper if needed, then open settings
//!   metaballs window [--battery]    run in an ordinary window
//!   metaballs quit            stop the running wallpaper
//!   metaballs set ...         change saved settings: --look id, --preset cat=id,
//!                             --set key=value, --pause, --resume, --reset
//!   metaballs bake [--seconds auto] [--fps 60] [--size 1920x1080] [--parallax] [--play]
//!   metaballs live           return to live rendering
//!   metaballs snapshot ...    render one frame to a PNG (see snapshot.rs)
//!   metaballs install         register the copy being run (used by install.ps1)
//!   metaballs uninstall       remove it again

// No console window on Windows; output still works when redirected to a file.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod config;
#[cfg(any(windows, test))]
mod coverage;
#[cfg(any(windows, test))]
mod pacing;
#[cfg(windows)]
mod install;
#[cfg_attr(not(windows), allow(dead_code))]
mod runner;
#[cfg_attr(not(windows), allow(dead_code))]
mod profile;
mod settings;
mod snapshot;
mod video;
#[cfg(windows)]
mod win;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPO_URL: &str = "https://github.com/hveide/metaballs";
/// What to paste into PowerShell to install or update.
pub const INSTALL_COMMAND: &str = "irm https://raw.githubusercontent.com/hveide/metaballs/main/install.ps1 | iex";

fn wallpaper(window: bool, simulate_battery: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        win::run(window, simulate_battery)
    }
    #[cfg(not(windows))]
    {
        let _ = (window, simulate_battery);
        Err("the wallpaper host for this platform is not built yet".to_string())
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args.first().map(String::as_str);
    match command {
        None | Some("window") => runner::log::init("metaballs"),
        Some("settings" | "open") => runner::log::init("settings"),
        Some("install") => runner::log::init("install"),
        _ => {}
    }
    let result = match command {
        None => wallpaper(false, false),
        Some("window") => wallpaper(true, args[1..].iter().any(|a| a == "--battery")),
        Some("settings") => settings::run(),
        Some("open") => {
            #[cfg(windows)]
            win::start_wallpaper();
            settings::run()
        }
        Some("bake") => video::command(&args[1..]),
        Some("live") => config::set_command(&["--live".into()]),
        Some("snapshot") => snapshot::run(&args[1..]),
        Some("set") => config::set_command(&args[1..]),
        Some("version") => {
            println!("{VERSION}");
            Ok(())
        }
        #[cfg(windows)]
        Some("quit") => {
            win::stop_wallpaper();
            Ok(())
        }
        #[cfg(windows)]
        Some("install") => install::install(&args[1..]),
        #[cfg(windows)]
        Some("uninstall") => install::uninstall(&args[1..]),
        Some(other) => Err(format!("unknown command {other}")),
    };
    if let Err(e) = result {
        info!("metaballs: {e}");
        #[cfg(windows)]
        match command {
            // The wallpaper starts unattended at sign-in: try again before bothering anyone.
            None => win::restart_after_failure(&e),
            Some("settings" | "open" | "window" | "install" | "uninstall") => win::error_box(&e),
            _ => {}
        }
        std::process::exit(1);
    }
}
