//! `metaballs install` and `metaballs uninstall`.
//!
//! `install.ps1` downloads the program into
//! `%LOCALAPPDATA%\Programs\Metaballs`, creates the Start Menu shortcut and
//! then runs `metaballs install` from there, which registers that copy with
//! Windows (start at sign-in, an entry under Settings > Apps) and starts it.
//! Everything is per user; nothing needs administrator rights.

use crate::{config, info, win};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const UNINSTALL_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Metaballs";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn key_exists(path: &str) -> bool {
    let mut key: HKEY = null_mut();
    if RegOpenKeyExW(HKEY_CURRENT_USER, wide(path).as_ptr(), 0, KEY_QUERY_VALUE, &mut key) != 0 {
        return false;
    }
    RegCloseKey(key);
    true
}

unsafe fn create_key(path: &str) -> Result<HKEY, String> {
    let mut key: HKEY = null_mut();
    let status = RegCreateKeyExW(HKEY_CURRENT_USER, wide(path).as_ptr(), 0, null(), 0, KEY_SET_VALUE, null(), &mut key, null_mut());
    if status != 0 {
        return Err(format!("could not write to the registry (error {status})"));
    }
    Ok(key)
}

unsafe fn set_string(key: HKEY, name: &str, value: &str) {
    let v = wide(value);
    RegSetValueExW(key, wide(name).as_ptr(), 0, REG_SZ, v.as_ptr() as *const u8, (v.len() * 2) as u32);
}

unsafe fn set_number(key: HKEY, name: &str, value: u32) {
    RegSetValueExW(key, wide(name).as_ptr(), 0, REG_DWORD, &value as *const u32 as *const u8, 4);
}

fn start_menu_shortcut() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(appdata).join("Microsoft\\Windows\\Start Menu\\Programs\\Metaballs.lnk"))
}

/// The folder install.ps1 installs into. Only this folder is ever deleted.
fn standard_install_dir() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Programs").join("Metaballs"))
}

pub fn install(args: &[String]) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().unwrap_or(Path::new("")).to_path_buf();
    let size_kb = std::fs::metadata(&exe).map(|m| (m.len() / 1024) as u32).unwrap_or(0);
    unsafe {
        let first = !key_exists(UNINSTALL_KEY);
        let key = create_key(UNINSTALL_KEY)?;
        set_string(key, "DisplayName", "Metaballs");
        set_string(key, "DisplayVersion", crate::VERSION);
        set_string(key, "Publisher", "hveide");
        set_string(key, "DisplayIcon", &exe.display().to_string());
        set_string(key, "InstallLocation", &dir.display().to_string());
        set_string(key, "UninstallString", &format!("\"{}\" uninstall", exe.display()));
        set_string(key, "QuietUninstallString", &format!("\"{}\" uninstall --quiet", exe.display()));
        set_string(key, "URLInfoAbout", crate::REPO_URL);
        set_number(key, "NoModify", 1);
        set_number(key, "NoRepair", 1);
        set_number(key, "EstimatedSize", size_kb);
        RegCloseKey(key);
        // Start with Windows by default; an update keeps whatever the user chose.
        if first || win::autostart_enabled() {
            win::set_autostart(true);
        }
        info!("registered {} ({})", exe.display(), if first { "new install" } else { "update" });
        if !args.iter().any(|a| a == "--no-start") {
            win::start_wallpaper();
            if first {
                let _ = std::process::Command::new(&exe).arg("settings").spawn();
            }
        }
    }
    Ok(())
}

pub fn uninstall(args: &[String]) -> Result<(), String> {
    let quiet = args.iter().any(|a| a == "--quiet");
    let title = wide("Metaballs");
    unsafe {
        if !quiet {
            let text = wide("Remove Metaballs and its settings from this computer?");
            if MessageBoxW(null_mut(), text.as_ptr(), title.as_ptr(), MB_YESNO | MB_ICONQUESTION) != IDYES {
                return Ok(());
            }
        }
        // Asked nicely, the wallpaper puts the normal desktop background back.
        win::stop_wallpaper();
        for _ in 0..40 {
            if !win::wallpaper_running() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        win::set_autostart(false);
        RegDeleteTreeW(HKEY_CURRENT_USER, wide(UNINSTALL_KEY).as_ptr());
        if let Some(link) = start_menu_shortcut() {
            let _ = std::fs::remove_file(link);
        }

        // A running program cannot delete itself, so a hidden command prompt
        // does it a moment after this process has gone.
        let mut script = String::from("ping -n 3 127.0.0.1 >nul & taskkill /f /im metaballs.exe >nul 2>&1 & ping -n 2 127.0.0.1 >nul");
        let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
        if let (Some(dir), Some(standard)) = (exe_dir, standard_install_dir()) {
            if dir == standard {
                script += &format!(" & rmdir /s /q \"{}\"", dir.display());
            }
        }
        let settings = config::dir();
        let in_appdata = std::env::var_os("APPDATA").is_some_and(|a| settings == PathBuf::from(a).join("Metaballs"));
        if in_appdata {
            script += &format!(" & rmdir /s /q \"{}\"", settings.display());
        }
        if !quiet {
            let text = wide("Metaballs was removed.");
            MessageBoxW(null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONINFORMATION);
        }
        std::process::Command::new("cmd")
            .raw_arg(format!("/s /c \"{script}\""))
            .current_dir(std::env::temp_dir())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("could not remove the files: {e}"))?;
    }
    Ok(())
}
